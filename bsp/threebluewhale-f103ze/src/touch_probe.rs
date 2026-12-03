// SPDX-License-Identifier: Apache-2.0
//! Opt-in 2046-family protocol probe for the Elite ME V6 2×17 connector.

use anova_device::{
    DeviceError, Request, Resource, Result,
    touch::{RawTouchPoint, RawTouchSample, RawTouchSource, TouchSample},
};
use anova_stm32f1::gpio::{Mode, Pin, Port, SavedPin, Speed};

const SCK: Pin = board_pin(Port::B, 1);
const DOUT: Pin = board_pin(Port::B, 2);
const DIN: Pin = board_pin(Port::F, 9);
const PEN: Pin = board_pin(Port::F, 10);
const CS: Pin = board_pin(Port::F, 11);

pub const REQUESTS: &[Request] = &[
    gpio_request(SCK),
    gpio_request(DOUT),
    gpio_request(DIN),
    gpio_request(PEN),
    gpio_request(CS),
    Request::shared_gate(3, 1), // APB2 GPIOB, keep the shared gate enabled.
    Request::shared_gate(7, 1), // APB2 GPIOF, same clock policy.
];

const fn board_pin(port: Port, number: u8) -> Pin {
    match Pin::new(port, number) {
        Some(pin) => pin,
        None => panic!("invalid touch probe pin"),
    }
}

const fn gpio_request(pin: Pin) -> Request {
    Request::exclusive(Resource::Gpio {
        port: pin.port().index(),
        pin: pin.number(),
    })
}

// The 12-bit differential conversions power down after each frame and rearm
// PENIRQ. See HR2046 Rev 2.0 fig. 8 and tables 2–6, and XPT2046 fig. 12.
const READ_X: u8 = 0xd0;
const READ_Y: u8 = 0x90;
const FRAME_BITS: usize = 24;
const DATA_BITS: u16 = 0x0fff;
const DATA_PADDING: u16 = 0x8007;
const MAX_PHASE_POLLS: usize = 256;

pub struct TouchProbe {
    sck: SavedPin,
    din: SavedPin,
    dout: SavedPin,
    pen: SavedPin,
    // Restore CS last, after restoring the clock and data configuration.
    cs: SavedPin,
    ticks: fn() -> u32,
    cycles: fn() -> Option<u32>,
    half_period_cycles: u32,
    frame_cycles: u32,
    armed: bool,
}

impl TouchProbe {
    /// # Safety
    /// Hold `REQUESTS` exclusively where applicable until this probe drops.
    /// Verify the 3.3 V resistive module orientation and connector routes.
    /// Keep GPIOB and GPIOF clocked and the HCLK/cycle counter configuration
    /// fixed. Call from a task with interrupts enabled. PB2 is input only and
    /// the board's BOOT1 strap remains wired through R318 (10 kΩ).
    pub unsafe fn acquire(
        hclk_hz: u32,
        ticks: fn() -> u32,
        cycles: fn() -> Option<u32>,
    ) -> Result<Self> {
        if !matches!(hclk_hz, 8_000_000 | 72_000_000) {
            return Err(DeviceError::InvalidArgument);
        }
        cycles().ok_or(DeviceError::Unsupported)?;

        // SAFETY: The caller holds every pin and their shared clock claims.
        // Select is driven inactive before changing the clock or data inputs.
        let mut probe = unsafe {
            Self {
                sck: SavedPin::capture(SCK),
                din: SavedPin::capture(DIN),
                dout: SavedPin::capture(DOUT),
                pen: SavedPin::capture(PEN),
                cs: SavedPin::capture(CS),
                ticks,
                cycles,
                half_period_cycles: hclk_hz / 1_000_000,
                // Both controller data sheets allow up to 1.6 ms per conversion.
                frame_cycles: (hclk_hz / 2_000) * 3,
                armed: false,
            }
        };
        // SAFETY: These modes match the confirmed roles. DOUT and PEN have no
        // MCU pull so the existing BOOT1 strap and panel pen bias stay intact.
        unsafe {
            probe.cs.configure(Mode::PushPull(Speed::Mhz2, true));
            probe.sck.configure(Mode::PushPull(Speed::Mhz2, false));
            probe.din.configure(Mode::PushPull(Speed::Mhz2, false));
            probe.dout.configure(Mode::Floating);
            probe.pen.configure(Mode::Floating);
        }
        Ok(probe)
    }

    /// Initialize or restore the pen detector with one complete power-down
    /// conversion. An idle ADC result carries no identification evidence.
    pub fn arm(&mut self, deadline: u32) -> Result<()> {
        self.conversion(READ_X, deadline).map(|_| ())
    }

    /// Active-low PEN level in its idle or powered-down state.
    pub fn pen_pressed(&self) -> bool {
        !self.pen.input_high()
    }

    /// Use a wrapping absolute scheduler tick within half a counter cycle.
    /// `Contact` is a raw observation for the existing touch sample filter.
    pub fn sample(&mut self, deadline: u32) -> Result<TouchSample> {
        self.check_deadline(deadline)?;
        if !self.armed {
            self.arm(deadline)?;
        }
        if !self.pen_pressed() {
            return Ok(TouchSample::Released);
        }
        let x = self.conversion(READ_X, deadline)?;
        let y = self.conversion(READ_Y, deadline)?;
        if !self.pen_pressed() {
            return Ok(TouchSample::Released);
        }
        match (coordinate(x), coordinate(y)) {
            (Some(x), Some(y)) => Ok(TouchSample::Contact(RawTouchSample {
                point: RawTouchPoint { x, y },
                pressure: None,
            })),
            _ => Ok(TouchSample::Invalid),
        }
    }

    fn conversion(&mut self, command: u8, deadline: u32) -> Result<u16> {
        self.check_deadline(deadline)?;
        let began = (self.cycles)().ok_or(DeviceError::Unsupported)?;
        self.cs.set_high(false);
        let result = self.shift(command, began).and_then(|value| {
            self.check_deadline(deadline)?;
            Ok(value)
        });
        self.idle_bus();
        self.armed = result.is_ok();
        result
    }

    fn shift(&mut self, command: u8, began: u32) -> Result<u16> {
        let mut received = 0;
        for index in 0..FRAME_BITS {
            let bit = index < 8 && command & (0x80 >> index) != 0;
            self.din.set_high(bit);
            self.wait_phase(began)?;
            self.sck.set_high(true);
            if index >= 8 {
                received = (received << 1) | u16::from(self.dout.input_high());
            }
            self.wait_phase(began)?;
            self.sck.set_high(false);
        }
        Ok(received)
    }

    fn wait_phase(&self, began: u32) -> Result<()> {
        let edge = (self.cycles)().ok_or(DeviceError::Unsupported)?;
        for _ in 0..MAX_PHASE_POLLS {
            let now = (self.cycles)().ok_or(DeviceError::Unsupported)?;
            if now.wrapping_sub(began) >= self.frame_cycles {
                return Err(DeviceError::Timeout);
            }
            if now.wrapping_sub(edge) >= self.half_period_cycles {
                return Ok(());
            }
        }
        Err(DeviceError::Timeout)
    }

    fn check_deadline(&self, deadline: u32) -> Result<()> {
        if (deadline.wrapping_sub((self.ticks)()) as i32) <= 0 {
            return Err(DeviceError::Timeout);
        }
        Ok(())
    }

    fn idle_bus(&mut self) {
        self.cs.set_high(true);
        self.sck.set_high(false);
        self.din.set_high(false);
    }
}

impl RawTouchSource for TouchProbe {
    fn sample(&mut self, deadline: u32) -> Result<TouchSample> {
        TouchProbe::sample(self, deadline)
    }
}

impl Drop for TouchProbe {
    fn drop(&mut self) {
        self.idle_bus();
    }
}

fn coordinate(frame: u16) -> Option<u16> {
    let sample = (frame >> 3) & DATA_BITS;
    // An undriven DOUT can read as a constant strap level, which cannot
    // establish protocol compatibility on this board.
    (frame & DATA_PADDING == 0 && (1..DATA_BITS).contains(&sample)).then_some(sample)
}
