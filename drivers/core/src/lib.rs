// SPDX-License-Identifier: Apache-2.0
#![no_std]

mod registry;
mod resource;

pub use registry::{Access, DeviceEntry, Registry, Service};
pub use resource::{Claim, Owner, Request, Resource, ResourceManager};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceError {
    InvalidArgument,
    InvalidDevice,
    InvalidHandle,
    InvalidState,
    AlreadyExists,
    NotFound,
    RegistryFull,
    ResourceBusy,
    ResourceConflict,
    Unsupported,
    NotInitialized,
    NotOpened,
    Busy,
    WouldBlock,
    Timeout,
    Cancelled,
    Nack,
    ArbitrationLost,
    PermissionDenied,
    Io,
    Faulted,
    CapacityExhausted,
}

pub type Result<T> = core::result::Result<T, DeviceError>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceId {
    slot: u16,
    generation: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceHandle {
    id: DeviceId,
    sequence: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceName([u8; 16]);

impl DeviceName {
    pub fn new(name: &str) -> Result<Self> {
        if name.is_empty()
            || name.len() > 16
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
        {
            return Err(DeviceError::InvalidArgument);
        }
        let mut bytes = [0; 16];
        bytes[..name.len()].copy_from_slice(name.as_bytes());
        Ok(Self(bytes))
    }

    pub fn as_str(&self) -> &str {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(16);
        core::str::from_utf8(&self.0[..end]).unwrap()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceClass {
    Character,
    Block,
    Gpio,
    Bus,
    Display,
    Input,
    Network,
    Timer,
    Other,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceCapabilities(u8);

impl DeviceCapabilities {
    pub const NONE: Self = Self(0);
    pub const CHARACTER: Self = Self(1);
    pub const OUTPUT: Self = Self(2);
    pub const ANALOG_INPUT: Self = Self(4);
    pub const SPI: Self = Self(8);
    pub const I2C: Self = Self(16);
    pub const DISPLAY: Self = Self(32);
    pub const TOUCH: Self = Self(64);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceState {
    Registered,
    Initializing,
    Initialized,
    Opening,
    Opened,
    Closing,
    Deinitializing,
    Faulted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeviceInfo {
    pub name: DeviceName,
    pub class: DeviceClass,
    pub capabilities: DeviceCapabilities,
}

pub trait Device {
    fn init(&mut self) -> Result<()>;
    /// Undo initialization, including partial initialization after an error.
    fn deinit(&mut self) -> Result<()>;
    fn open(&mut self) -> Result<()> {
        Ok(())
    }
    fn close(&mut self) -> Result<()> {
        Ok(())
    }
    fn character(&mut self) -> Option<&mut dyn CharacterDevice> {
        None
    }
    fn analog_input(&mut self) -> Option<&mut dyn AnalogInput> {
        None
    }
    fn output(&mut self) -> Option<&mut dyn OutputPin> {
        None
    }
    fn spi(&mut self) -> Option<&mut dyn SpiBus> {
        None
    }
    fn i2c(&mut self) -> Option<&mut dyn I2cBus> {
        None
    }
    fn display(&mut self) -> Option<&mut dyn display::DisplayDevice> {
        None
    }
    fn touch(&mut self) -> Option<&mut dyn touch::TouchDevice> {
        None
    }
}

pub trait CharacterDevice {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize>;
    fn write(&mut self, buffer: &[u8]) -> Result<usize>;

    fn write_str(&mut self, text: &str) -> Result<usize> {
        self.write(text.as_bytes())
    }
}

pub trait OutputPin {
    fn set_high(&mut self) -> Result<()>;
    fn set_low(&mut self) -> Result<()>;
}

pub mod button;
pub mod buzzer;
pub mod display;
pub mod touch;

pub trait AnalogInput {
    fn sample(&mut self) -> Result<u16>;
}

/// One select-to-release SPI transaction. Deadline is an absolute tick in
/// the driver's wrapping clock domain, within half a cycle of the caller.
pub trait SpiBus {
    fn transfer(&mut self, tx: &[u8], rx: &mut [u8], deadline: u32) -> Result<()>;
}

/// One 7-bit I2C transaction with a repeated START when both phases exist.
/// Deadline has the same contract as on `SpiBus`.
pub trait I2cBus {
    fn write_read(&mut self, address: u8, tx: &[u8], rx: &mut [u8], deadline: u32) -> Result<()>;
}
