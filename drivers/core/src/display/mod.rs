// SPDX-License-Identifier: Apache-2.0
//! Allocation-free RGB565 display lifecycle and partial rendering.

mod drawing;
mod font;
mod geometry;
mod ili9341;
mod pixel_cat;
#[cfg(test)]
mod tests;

use crate::{DeviceError, Result};

pub use drawing::DisplayDevice;
pub use geometry::{Dimensions, Orientation, Rect, Window};
pub use ili9341::Ili9341;
pub use pixel_cat::{PIXEL_CAT, PIXEL_CAT_SIZE};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Rgb565(pub u16);

impl Rgb565 {
    pub const RED: Self = Self(0xf800);
    pub const GREEN: Self = Self(0x07e0);
    pub const BLUE: Self = Self(0x001f);
    pub const WHITE: Self = Self(0xffff);
    pub const BLACK: Self = Self(0x0000);
    pub const YELLOW: Self = Self(0xffe0);
    pub const CYAN: Self = Self(0x07ff);
    pub const MAGENTA: Self = Self(0xf81f);

    pub const fn from_rgb888(red: u8, green: u8, blue: u8) -> Self {
        Self(((red as u16 & 0xf8) << 8) | ((green as u16 & 0xfc) << 3) | (blue as u16 >> 3))
    }

    pub const fn raw(self) -> u16 {
        self.0
    }

    pub const fn to_be_bytes(self) -> [u8; 2] {
        self.0.to_be_bytes()
    }

    pub const fn swap_red_blue(self) -> Self {
        Self(((self.0 & 0xf800) >> 11) | (self.0 & 0x07e0) | ((self.0 & 0x001f) << 11))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PixelSource<'a> {
    Slice(&'a [Rgb565]),
    Repeat { color: Rgb565, count: u32 },
}

/// Synchronous protocol operations using the backend's absolute wrapping ticks.
///
/// The deadline must be within half the clock's wrapping period at the call.
/// A command and its associated data, read or pixel phase form one operation.
/// The transport must serialize it against other users of the same bus. The
/// controller must coordinate any longer bus reservation its protocol needs.
///
/// A return, including timeout or cancellation, ends all use of borrowed
/// slices. A backend that cannot prove DMA has stopped needs owned storage
/// and the bus driver's quarantine policy. Cleanup may outlive the transfer
/// deadline, but must use a separate bounded stop path.
pub trait LcdTransport {
    fn command(&mut self, command: u16, parameters: &[u8], deadline: u32) -> Result<()>;
    fn read(&mut self, command: u16, data: &mut [u8], deadline: u32) -> Result<()>;
    fn write_pixels(&mut self, command: u16, pixels: PixelSource<'_>, deadline: u32) -> Result<()>;
    fn set_reset(&mut self, asserted: bool, deadline: u32) -> Result<()>;
    fn set_backlight(&mut self, enabled: bool, deadline: u32) -> Result<()>;
    fn recover(&mut self, deadline: u32) -> Result<()>;
}

/// Panel protocol operations in the controller's configured logical orientation.
///
/// A write always sets its complete address window before the pixel phase. Send
/// one RGB565 value per window pixel, left to right and then top to bottom.
/// As with the transport, every return ends use of borrowed slices. An ordinary
/// write error may leave a partial update, and an ordinary orientation or power
/// error preserves the previous mode. If safe reuse or the mode is uncertain,
/// return `Faulted`. Deinitialization must handle partially initialized hardware.
pub trait LcdController {
    /// Return the verified controller ID when the panel allows readback.
    fn initialize(&mut self, orientation: Orientation, deadline: u32) -> Result<Option<u32>>;
    fn deinitialize(&mut self, deadline: u32) -> Result<()>;
    fn set_orientation(&mut self, orientation: Orientation, deadline: u32) -> Result<()>;
    fn write_pixels(
        &mut self,
        window: Window,
        pixels: PixelSource<'_>,
        deadline: u32,
    ) -> Result<()>;
    fn sleep(&mut self, deadline: u32) -> Result<()>;
    fn wake(&mut self, deadline: u32) -> Result<()>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisplayState {
    Uninitialized,
    Initializing,
    Ready,
    Sleeping,
    Faulted,
}

pub struct Display<C> {
    controller: C,
    native: Dimensions,
    orientation: Orientation,
    state: DisplayState,
}

impl<C: LcdController> Display<C> {
    pub const fn new(controller: C, native: Dimensions) -> Self {
        Self {
            controller,
            native,
            orientation: Orientation::Deg0,
            state: DisplayState::Uninitialized,
        }
    }

    pub const fn state(&self) -> DisplayState {
        self.state
    }

    pub fn initialize(&mut self, deadline: u32) -> Result<Option<u32>> {
        if self.state != DisplayState::Uninitialized {
            return Err(self.operation_error());
        }
        if self.native.width == 0 || self.native.height == 0 {
            return Err(DeviceError::InvalidArgument);
        }
        self.state = DisplayState::Initializing;
        let result = self.controller.initialize(self.orientation, deadline);
        self.state = if result.is_ok() {
            DisplayState::Ready
        } else {
            DisplayState::Faulted
        };
        result
    }

    pub fn deinitialize(&mut self, deadline: u32) -> Result<()> {
        if self.state == DisplayState::Uninitialized {
            return Ok(());
        }
        let result = self.controller.deinitialize(deadline);
        self.state = if result.is_ok() {
            self.orientation = Orientation::Deg0;
            DisplayState::Uninitialized
        } else {
            DisplayState::Faulted
        };
        result
    }

    pub fn sleep(&mut self, deadline: u32) -> Result<()> {
        self.ensure_ready()?;
        let result = self.controller.sleep(deadline);
        self.finish(result)?;
        self.state = DisplayState::Sleeping;
        Ok(())
    }

    pub fn wake(&mut self, deadline: u32) -> Result<()> {
        if self.state != DisplayState::Sleeping {
            return Err(self.operation_error());
        }
        let result = self.controller.wake(deadline);
        self.finish(result)?;
        self.state = DisplayState::Ready;
        Ok(())
    }

    fn ensure_ready(&self) -> Result<()> {
        if self.state == DisplayState::Ready {
            Ok(())
        } else {
            Err(self.operation_error())
        }
    }

    fn operation_error(&self) -> DeviceError {
        match self.state {
            DisplayState::Uninitialized => DeviceError::NotInitialized,
            DisplayState::Faulted => DeviceError::Faulted,
            _ => DeviceError::InvalidState,
        }
    }

    fn finish(&mut self, result: Result<()>) -> Result<()> {
        if result == Err(DeviceError::Faulted) {
            self.state = DisplayState::Faulted;
        }
        result
    }
}

impl<C: LcdController> DisplayDevice for Display<C> {
    fn dimensions(&self) -> Dimensions {
        self.orientation.dimensions(self.native)
    }

    fn orientation(&self) -> Orientation {
        self.orientation
    }

    fn set_orientation(&mut self, orientation: Orientation, deadline: u32) -> Result<()> {
        self.ensure_ready()?;
        let result = self.controller.set_orientation(orientation, deadline);
        self.finish(result)?;
        self.orientation = orientation;
        Ok(())
    }

    fn fill_rect(&mut self, rect: Rect, color: Rgb565, deadline: u32) -> Result<()> {
        self.ensure_ready()?;
        let Some(window) = rect.clip(self.dimensions()) else {
            return Ok(());
        };
        let pixels = PixelSource::Repeat {
            color,
            count: window.pixel_count(),
        };
        let result = self.controller.write_pixels(window, pixels, deadline);
        self.finish(result)
    }

    fn write_pixels(&mut self, rect: Rect, pixels: &[Rgb565], deadline: u32) -> Result<()> {
        self.ensure_ready()?;
        if u32::try_from(pixels.len()) != Ok(rect.pixel_count()) {
            return Err(DeviceError::InvalidArgument);
        }
        if rect.is_empty() {
            return Ok(());
        }
        let window = rect
            .clip(self.dimensions())
            .filter(|window| window.rect() == rect)
            .ok_or(DeviceError::InvalidArgument)?;
        let result = self
            .controller
            .write_pixels(window, PixelSource::Slice(pixels), deadline);
        self.finish(result)
    }

    fn sleep(&mut self, deadline: u32) -> Result<()> {
        Display::sleep(self, deadline)
    }

    fn wake(&mut self, deadline: u32) -> Result<()> {
        Display::wake(self, deadline)
    }
}
