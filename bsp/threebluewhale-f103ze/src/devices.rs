// SPDX-License-Identifier: Apache-2.0
//! Resource keys and adapters for the configured Elite ME V6 hardware.

use crate::{Led, usart};
use anova_device::{
    CharacterDevice, Device, DeviceCapabilities as Caps, DeviceClass, DeviceError as Error,
    DeviceInfo, DeviceName, OutputPin, Request, Resource, Result,
};

const fn gpio(port: u8, pin: u8) -> Resource {
    assert!(port < 7 && pin < 16);
    Resource::Gpio { port, pin }
}

const fn mmio(start: usize, length: usize) -> Request {
    Request::exclusive(Resource::Mmio { start, length })
}

pub const LED_REQUESTS: &[Request] = &[Request::exclusive(gpio(1, 5)), Request::shared_gate(3, 1)];

pub const BEEP_REQUESTS: &[Request] = &[Request::exclusive(gpio(1, 8)), Request::shared_gate(3, 1)];

/// DS0 on the documented TIM3_CH2 partial-remap route.
pub struct PwmLed {
    pin: anova_stm32f1::gpio::Gpio,
    previous_remap: u32,
}

impl PwmLed {
    /// # Safety
    /// Temporarily own PB5, TIM3 and its remap field. The Led owner must stay
    /// dormant. This board uses full SWJ with no other MAPR writer.
    /// TIM3 channel 2 must already drive inactive high.
    pub unsafe fn init() -> Self {
        use anova_stm32f1::gpio::{Gpio, Mode, Pin, Port, Speed};
        // SAFETY: The caller owns the remap and preserves full SWJ.
        let previous_remap = unsafe { crate::timer::set_tim3_remap(2) };
        // SAFETY: DS0 is a verified active-low output and the timer is inactive.
        let pin = unsafe {
            Gpio::configure(
                Pin::new(Port::B, 5).unwrap(),
                Mode::AlternatePushPull(Speed::Mhz2, true),
            )
        };
        Self {
            pin,
            previous_remap,
        }
    }

    pub fn high(&self) -> bool {
        self.pin.input_high()
    }

    /// Restore inactive GPIO operation before the normal Led owner resumes.
    pub fn restore(self) {
        use anova_stm32f1::gpio::{Mode, Speed};
        // SAFETY: DS0 permits push-pull high, and the remap is still owned.
        unsafe {
            self.pin.release(Mode::PushPull(Speed::Mhz2, true));
            crate::timer::set_tim3_remap(self.previous_remap);
        }
    }
}

pub const TIM4_REQUESTS: &[Request] = &[
    Request::exclusive(Resource::Timer(4)),
    Request::exclusive(Resource::Interrupt(30 + 16)),
    mmio(0x4000_0800, 0x400),
];

/// The default, non-remapped TIM4_CH1 pin.
pub struct Tim4Output(anova_stm32f1::gpio::Gpio);

impl Tim4Output {
    /// # Safety
    /// Own PB6, verify the board connection and safe push-pull operation, and
    /// ensure TIM4 is in its default remap and already drives inactive low.
    pub unsafe fn init() -> Self {
        use anova_stm32f1::gpio::{Gpio, Mode, Pin, Port, Speed};
        let pin = Pin::new(Port::B, 6).unwrap();
        // SAFETY: GPIO route ownership and inactive level are verified by the caller.
        Self(unsafe { Gpio::configure(pin, Mode::AlternatePushPull(Speed::Mhz2, false)) })
    }

    pub fn park_low(self) {
        use anova_stm32f1::gpio::{Mode, Speed};
        // SAFETY: The confirmed board route permits push-pull inactive low.
        unsafe { self.0.release(Mode::PushPull(Speed::Mhz2, false)) };
    }
}

/// The active buzzer control line on the Elite ME V6.
pub struct ActiveBuzzer(anova_stm32f1::gpio::Output);

impl ActiveBuzzer {
    /// # Safety
    /// Own PB8 and keep its gate available. Verify that push-pull operation
    /// and the supplied inactive level are safe for the board's buzzer stage.
    pub unsafe fn init(inactive_high: bool) -> Self {
        use anova_stm32f1::gpio::{Output, Port};
        // SAFETY: The caller verified the board route and owns the pin.
        Self(unsafe { Output::new(Port::B, 8, inactive_high) })
    }

    pub fn high(&self) -> bool {
        self.0.input_high()
    }
}

/// Verified PB8 buzzer control using the default TIM4_CH3 mapping.
pub struct BuzzerPwm(anova_stm32f1::gpio::Gpio);

impl BuzzerPwm {
    /// # Safety
    /// Own PB8 and TIM4_CH3. The timer must already drive inactive low,
    /// with the default TIM4 mapping and no other owner of its registers.
    pub unsafe fn init() -> Self {
        use anova_stm32f1::gpio::{Gpio, Mode, Pin, Port, Speed};
        // SAFETY: V6 Q3 has a series base resistor and permits this control waveform.
        Self(unsafe {
            Gpio::configure(
                Pin::new(Port::B, 8).unwrap(),
                Mode::AlternatePushPull(Speed::Mhz2, false),
            )
        })
    }

    pub fn high(&self) -> bool {
        self.0.input_high()
    }

    pub fn park_low(self) {
        use anova_stm32f1::gpio::{Mode, Speed};
        // SAFETY: V6 Q3 is off at the documented inactive-low level.
        unsafe { self.0.release(Mode::PushPull(Speed::Mhz2, false)) };
    }
}

impl OutputPin for ActiveBuzzer {
    fn set_low(&mut self) -> Result<()> {
        self.0.set_high(false);
        Ok(())
    }

    fn set_high(&mut self) -> Result<()> {
        self.0.set_high(true);
        Ok(())
    }
}

/// Passive buzzer adapter for an operator-verified TIM4 channel 1 route.
pub struct PwmTone {
    timer: crate::timer::Tim4,
    clock_hz: u32,
}

impl PwmTone {
    /// # Safety
    /// Own and configure the GPIO route and verify that it can safely be
    /// driven at the supplied timer clock and all requested tone settings.
    /// Keep the route exclusively owned until this adapter is dropped.
    pub unsafe fn new(timer: crate::timer::Tim4, clock_hz: u32) -> Self {
        Self { timer, clock_hz }
    }
}

impl anova_device::buzzer::ToneOutput for PwmTone {
    fn start(&mut self, tone: anova_device::buzzer::Tone, active_high: bool) -> Result<()> {
        use crate::timer::{Duty, Period};
        let period =
            Period::for_hz(self.clock_hz, tone.frequency_hz).ok_or(Error::InvalidArgument)?;
        let duty = Duty::from_basis_points(period.reload, tone.duty_basis_points)
            .ok_or(Error::InvalidArgument)?;
        // SAFETY: The constructor requires a verified output route and ownership.
        unsafe { self.timer.start_pwm(period, duty, active_high) };
        Ok(())
    }

    fn stop(&mut self, _active_high: bool) -> Result<()> {
        self.timer.stop_pwm();
        Ok(())
    }
}

/// The USART remains configured for terminal diagnostics after logical deinit.
pub const CONSOLE_RESERVATIONS: &[Request] = &[
    Request::exclusive(gpio(0, 9)),
    Request::exclusive(gpio(0, 10)),
    Request::exclusive(Resource::Peripheral(1)),
    Request::exclusive(Resource::Interrupt(37 + 16)),
    Request::shared_gate(2, 1),
    Request::exclusive(Resource::ClockGate(14)),
    mmio(0x4001_3800, 0x400),
];

pub const SYSTEM_RESERVATIONS: &[Request] = &[
    Request::exclusive(gpio(0, 13)),
    Request::exclusive(gpio(0, 14)),
    Request::exclusive(Resource::Interrupt(11)),
    Request::exclusive(Resource::Interrupt(14)),
    Request::exclusive(Resource::Interrupt(15)),
    Request::exclusive(Resource::Interrupt(12 + 16)),
    mmio(0x4002_1000, 0x400),  // RCC and the active system clock
    mmio(0x4002_2000, 0x400),  // Flash controller
    mmio(0xe000_e000, 0x1000), // System Control Space
    mmio(0xe000_1000, 0x1000), // DWT
    mmio(0x4001_0000, 0x400),  // AFIO, including SWD assignment
    mmio(0x4001_0800, 0x400),  // GPIOA bank, including SWD pins
    mmio(0x4001_0c00, 0x400),  // GPIOB bank, including PB5
];

pub struct LedDevice(Option<Led>);

impl LedDevice {
    /// # Safety
    /// Keep PB5 and its gate reserved before initialization. Serialize RCC
    /// and GPIOB configuration writes for the lifetime of this adapter.
    pub unsafe fn adopt(led: Led) -> Self {
        Self(Some(led))
    }
}

impl Device for LedDevice {
    fn init(&mut self) -> Result<()> {
        if self.0.is_none() {
            // SAFETY: This BSP adapter is used under the M8 PB5/gate claims.
            // Boot has finished GPIO/RCC setup and no other M8 driver writes
            // the GPIOB configuration or RCC enable registers.
            self.0 = Some(unsafe { Led::init() });
        }
        Ok(())
    }

    fn deinit(&mut self) -> Result<()> {
        if let Some(led) = self.0.take() {
            led.release();
        }
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        self.set_high()
    }

    fn output(&mut self) -> Option<&mut dyn OutputPin> {
        Some(self)
    }
}

impl OutputPin for LedDevice {
    fn set_high(&mut self) -> Result<()> {
        self.0.as_mut().ok_or(Error::NotInitialized)?.set(false);
        Ok(())
    }

    fn set_low(&mut self) -> Result<()> {
        self.0.as_mut().ok_or(Error::NotInitialized)?.set(true);
        Ok(())
    }
}

pub struct ConsoleDevice(usart::Usart1);

impl ConsoleDevice {
    pub fn adopt(uart: usart::Usart1) -> Self {
        Self(uart)
    }
}

fn serial_error(error: usart::Error) -> Error {
    match error {
        usart::Error::InvalidBaud => Error::InvalidArgument,
        usart::Error::Timeout => Error::Timeout,
        usart::Error::Receive(_) => Error::Io,
    }
}

impl Device for ConsoleDevice {
    fn init(&mut self) -> Result<()> {
        Ok(())
    }

    fn deinit(&mut self) -> Result<()> {
        self.close()
    }

    fn close(&mut self) -> Result<()> {
        self.0.flush().map_err(serial_error)
    }

    fn character(&mut self) -> Option<&mut dyn CharacterDevice> {
        Some(self)
    }
}

impl CharacterDevice for ConsoleDevice {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        match self.0.receive().map_err(serial_error)? {
            Some(byte) => {
                buffer[0] = byte;
                Ok(1)
            }
            None => Err(Error::WouldBlock),
        }
    }

    fn write(&mut self, buffer: &[u8]) -> Result<usize> {
        // One bounded TXE poll per call keeps one loan independent of length.
        let Some(&byte) = buffer.first() else {
            return Ok(0);
        };
        self.0.send(byte).map_err(serial_error)?;
        Ok(1)
    }
}

pub fn led_info() -> DeviceInfo {
    DeviceInfo {
        name: DeviceName::new("led0").unwrap(),
        class: DeviceClass::Gpio,
        capabilities: Caps::OUTPUT,
    }
}

pub fn console_info() -> DeviceInfo {
    DeviceInfo {
        name: DeviceName::new("uart0").unwrap(),
        class: DeviceClass::Character,
        capabilities: Caps::CHARACTER,
    }
}

#[cfg(feature = "confirmed-m9-potentiometer")]
pub mod potentiometer {
    use super::*;
    use anova_device::AnalogInput;
    use anova_stm32f1::{
        adc::{Adc1, Error as AdcError, SampleTime},
        gpio::{Pin, Port},
        rcc::Clocks,
    };

    pub const REQUESTS: &[Request] = &[
        Request::exclusive(gpio(2, 1)),
        Request::shared_gate(4, 1),
        Request::exclusive(Resource::Peripheral(9)),
        Request::exclusive(Resource::ClockGate(9)),
        Request::exclusive(Resource::AdcPrescaler),
        mmio(0x4001_2400, 0x400),
    ];

    pub fn info() -> DeviceInfo {
        DeviceInfo {
            name: DeviceName::new("pot0").unwrap(),
            class: DeviceClass::Other,
            capabilities: Caps::ANALOG_INPUT,
        }
    }

    pub struct Potentiometer {
        clocks: Clocks,
        adc: Option<Adc1>,
    }

    impl Potentiometer {
        /// # Safety
        /// Register and initialize only under REQUESTS. The operator confirms
        /// jumper 13 and the full potentiometer swing within the ADC range.
        pub unsafe fn new(clocks: Clocks) -> Self {
            Self { clocks, adc: None }
        }
    }

    impl Device for Potentiometer {
        fn init(&mut self) -> Result<()> {
            if self.adc.is_some() {
                return Err(Error::InvalidState);
            }
            let pin = Pin::new(Port::C, 1).unwrap();
            // SAFETY: The BSP constructor requires the board check and claims.
            self.adc = Some(
                unsafe { Adc1::init(pin, SampleTime::Cycles239_5, self.clocks) }.map_err(error)?,
            );
            Ok(())
        }

        fn deinit(&mut self) -> Result<()> {
            self.adc = None;
            Ok(())
        }

        fn analog_input(&mut self) -> Option<&mut dyn AnalogInput> {
            Some(self)
        }
    }

    impl AnalogInput for Potentiometer {
        fn sample(&mut self) -> Result<u16> {
            self.adc
                .as_mut()
                .ok_or(Error::NotInitialized)?
                .sample()
                .map_err(error)
        }
    }

    fn error(error: AdcError) -> Error {
        match error {
            AdcError::InvalidClock => Error::InvalidArgument,
            AdcError::NotReady => Error::NotInitialized,
            _ => Error::Timeout,
        }
    }
}
