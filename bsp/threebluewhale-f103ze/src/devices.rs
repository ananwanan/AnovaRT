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
