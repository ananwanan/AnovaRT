// SPDX-License-Identifier: Apache-2.0
//! ADC1 single regular conversions for STM32F103 external channels.

use crate::gpio::{Pin, Port};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidClock,
    ResetCalibrationTimeout,
    CalibrationTimeout,
    ConversionTimeout,
    NotReady,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum SampleTime {
    Cycles1_5,
    Cycles7_5,
    Cycles13_5,
    Cycles28_5,
    Cycles41_5,
    Cycles55_5,
    Cycles71_5,
    Cycles239_5,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Channel(u8);

impl Channel {
    pub const fn from_pin(pin: Pin) -> Option<Self> {
        match (pin.port(), pin.number()) {
            (Port::A, n @ 0..=7) => Some(Self(n)),
            (Port::B, n @ 0..=1) => Some(Self(8 + n)),
            (Port::C, n @ 0..=5) => Some(Self(10 + n)),
            _ => None,
        }
    }

    pub const fn number(self) -> u8 {
        self.0
    }

    const fn sample_field(self) -> (usize, u32) {
        if self.0 < 10 {
            (0x10, self.0 as u32 * 3)
        } else {
            (0x0c, (self.0 as u32 - 10) * 3)
        }
    }
}

fn clock_select(pclk2: u32) -> Option<u32> {
    [2, 4, 6, 8]
        .into_iter()
        .position(|divider| pclk2 != 0 && pclk2 <= 14_000_000 * divider)
        .map(|encoding| encoding as u32)
}

/// Estimate input voltage relative to measured VREF-.
pub const fn millivolts(raw: u16, reference_mv: u32) -> Option<u32> {
    if raw > 4095 || reference_mv == 0 {
        return None;
    }
    Some((raw as u64 * reference_mv as u64 / 4095) as u32)
}

const ADON: u32 = 1;
const CAL: u32 = 1 << 2;
const RSTCAL: u32 = 1 << 3;
const SOFTWARE_TRIGGER: u32 = (7 << 17) | (1 << 20);
const SWSTART: u32 = 1 << 22;
const EOC: u32 = 1 << 1;

fn wait(mut ready: impl FnMut() -> bool, polls: u32, timeout: Error) -> Result<(), Error> {
    for _ in 0..polls {
        if ready() {
            return Ok(());
        }
    }
    Err(timeout)
}

fn calibrate(
    mut write: impl FnMut(u32),
    mut read: impl FnMut() -> u32,
    polls: u32,
) -> Result<(), Error> {
    write(ADON | RSTCAL);
    wait(
        || read() & RSTCAL == 0,
        polls,
        Error::ResetCalibrationTimeout,
    )?;
    write(ADON | CAL);
    wait(|| read() & CAL == 0, polls, Error::CalibrationTimeout)
}

#[cfg(target_os = "none")]
mod hardware {
    use super::*;
    use crate::{
        gpio::{Gpio, Mode},
        mmio,
        rcc::Clocks,
    };
    use anova_cortex_m::{delay_iterations, interrupt::critical_section};

    const BASE: usize = 0x4001_2400;
    const RCC: usize = 0x4002_1000;
    const ADC1_GATE: u32 = 1 << 9;
    const POLLS: u32 = 4096;

    fn read(offset: usize) -> u32 {
        // SAFETY: Private call sites use aligned ADC1 registers while clocked.
        unsafe { mmio::read(BASE + offset) }
    }

    fn write(offset: usize, value: u32) {
        // SAFETY: Private call sites use aligned ADC1 registers while clocked.
        unsafe { mmio::write(BASE + offset, value) }
    }

    pub struct Adc1 {
        pin: Option<Gpio>,
        previous_prescaler: u32,
        ready: bool,
    }

    impl Adc1 {
        /// # Safety
        /// Own ADC1, the shared ADC prescaler and the analog pin. ADC2/ADC3
        /// must be idle. Supply the current clock tree and a confirmed analog
        /// input within its electrical limits. Floating input must be safe on release.
        pub unsafe fn init(pin: Pin, sample: SampleTime, clocks: Clocks) -> Result<Self, Error> {
            let channel = Channel::from_pin(pin).ok_or(Error::NotReady)?;
            let prescaler = clock_select(clocks.pclk2_hz).ok_or(Error::InvalidClock)?;
            let previous_prescaler = critical_section(|| {
                // SAFETY: ADC1 and the prescaler are exclusively owned. PRIMASK
                // serializes updates to shared RCC registers.
                unsafe {
                    let config = mmio::read(RCC + 4);
                    mmio::write(RCC + 4, (config & !(3 << 14)) | (prescaler << 14));
                    mmio::write(RCC + 0x18, mmio::read(RCC + 0x18) | ADC1_GATE);
                    let _ = mmio::read(RCC + 0x18);
                    let reset = mmio::read(RCC + 0x0c);
                    mmio::write(RCC + 0x0c, reset | ADC1_GATE);
                    mmio::write(RCC + 0x0c, reset & !ADC1_GATE);
                    config & (3 << 14)
                }
            });
            // SAFETY: The caller owns and verifies the requested analog pin.
            let pin = unsafe { Gpio::configure(pin, Mode::Analog) };
            let mut adc = Self {
                pin: Some(pin),
                previous_prescaler,
                ready: false,
            };
            let (offset, shift) = channel.sample_field();
            write(offset, (sample as u32) << shift);
            write(0x34, u32::from(channel.number()));
            write(8, ADON);
            // Each iteration takes at least one HCLK cycle. 128 iterations
            // exceed both the 1 us startup time and two ADC clocks for /2..8
            // in the supported board clock profiles.
            delay_iterations(128);
            calibrate(|word| write(8, word), || read(8), POLLS)?;
            adc.ready = true;
            Ok(adc)
        }

        pub fn sample(&mut self) -> Result<u16, Error> {
            if !self.ready {
                return Err(Error::NotReady);
            }
            let _ = read(0x4c);
            write(8, ADON | SOFTWARE_TRIGGER | SWSTART);
            if let Err(error) = wait(|| read(0) & EOC != 0, POLLS, Error::ConversionTimeout) {
                write(8, 0);
                self.ready = false;
                return Err(error);
            }
            Ok((read(0x4c) & 0xfff) as u16)
        }
    }

    impl Drop for Adc1 {
        fn drop(&mut self) {
            write(8, 0);
            critical_section(|| {
                // SAFETY: The ADC gate and prescaler are still owned.
                unsafe {
                    mmio::write(RCC + 0x18, mmio::read(RCC + 0x18) & !ADC1_GATE);
                    mmio::write(
                        RCC + 4,
                        (mmio::read(RCC + 4) & !(3 << 14)) | self.previous_prescaler,
                    );
                }
            });
            if let Some(pin) = self.pin.take() {
                // SAFETY: Initialization requires a floating-safe release state.
                unsafe { pin.release(Mode::Floating) };
            }
        }
    }
}
#[cfg(target_os = "none")]
pub use hardware::Adc1;

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    #[test]
    fn checks_channel_clock_and_voltage_boundaries() {
        let channel = Channel::from_pin(Pin::new(Port::C, 1).unwrap()).unwrap();
        assert_eq!(channel.number(), 11);
        assert_eq!(channel.sample_field(), (0x0c, 3));
        assert!(Channel::from_pin(Pin::new(Port::C, 6).unwrap()).is_none());
        assert_eq!(clock_select(8_000_000), Some(0));
        assert_eq!(clock_select(72_000_000), Some(2));
        assert_eq!(clock_select(112_000_001), None);
        assert_eq!(millivolts(4095, u32::MAX), Some(u32::MAX));
        assert_eq!(millivolts(0, 3300), Some(0));
        assert_eq!(millivolts(4096, 3300), None);
        assert_eq!(millivolts(1, 0), None);
    }

    #[test]
    fn calibrates_in_order_and_returns_bounded_errors() {
        let stage = Cell::new(0);
        assert_eq!(
            calibrate(
                |word| {
                    assert_eq!(word, [ADON | RSTCAL, ADON | CAL][stage.get()]);
                    stage.set(stage.get() + 1);
                },
                || 0,
                3
            ),
            Ok(())
        );
        assert_eq!(stage.get(), 2);
        assert_eq!(
            calibrate(|_| {}, || RSTCAL, 2),
            Err(Error::ResetCalibrationTimeout)
        );
        assert_eq!(calibrate(|_| {}, || CAL, 2), Err(Error::CalibrationTimeout));
        let polls = Cell::new(0);
        assert_eq!(
            wait(
                || {
                    polls.set(polls.get() + 1);
                    false
                },
                3,
                Error::ConversionTimeout
            ),
            Err(Error::ConversionTimeout)
        );
        assert_eq!(polls.get(), 3);
    }

    #[test]
    fn selects_software_trigger_and_eoc() {
        assert_eq!(SOFTWARE_TRIGGER | SWSTART, 0x5e_0000);
        assert_eq!(EOC, 2);
    }
}
