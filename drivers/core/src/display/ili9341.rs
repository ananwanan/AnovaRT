// SPDX-License-Identifier: Apache-2.0
//! ILI9341 command protocol for a 240-by-320 panel with RGB565.

use super::{Dimensions, LcdController, LcdTransport, Orientation, PixelSource, Window};
use crate::{DeviceError, Result};

/// Controller for a board explicitly configured for the ILI9341 command set.
/// The delay callback sleeps for the requested milliseconds within the
/// absolute tick deadline. The device loan must cover the complete call.
pub struct Ili9341<T> {
    transport: T,
    delay_ms: fn(u32, u32) -> Result<()>,
    bgr: bool,
}

impl<T: LcdTransport> Ili9341<T> {
    pub const NATIVE: Dimensions = Dimensions::new(240, 320);

    pub const fn new(transport: T, delay_ms: fn(u32, u32) -> Result<()>, bgr: bool) -> Self {
        Self {
            transport,
            delay_ms,
            bgr,
        }
    }

    fn display_on(&mut self, deadline: u32) -> Result<()> {
        self.transport.command(0x11, &[], deadline)?;
        (self.delay_ms)(120, deadline)?;
        self.transport.command(0x29, &[], deadline)?;
        self.transport.set_backlight(true, deadline)
    }
}

impl<T: LcdTransport> LcdController for Ili9341<T> {
    fn initialize(&mut self, orientation: Orientation, deadline: u32) -> Result<Option<u32>> {
        self.transport.set_backlight(false, deadline)?;
        self.transport.command(0x01, &[], deadline)?;
        (self.delay_ms)(120, deadline)?;
        self.transport.command(0x3a, &[0x55], deadline)?;
        self.set_orientation(orientation, deadline)?;
        self.display_on(deadline)?;
        // A board can select the known protocol without successful readback.
        Ok(None)
    }

    fn deinitialize(&mut self, deadline: u32) -> Result<()> {
        let backlight = self.transport.set_backlight(false, deadline);
        let off = self.transport.command(0x28, &[], deadline);
        let recover = self.transport.recover(deadline);
        backlight.and(off).and(recover)
    }

    fn set_orientation(&mut self, orientation: Orientation, deadline: u32) -> Result<()> {
        let scan = match orientation {
            Orientation::Deg0 => 0x40,
            Orientation::Deg90 => 0x20,
            Orientation::Deg180 => 0x80,
            Orientation::Deg270 => 0xe0,
        };
        self.transport
            .command(0x36, &[scan | (u8::from(self.bgr) << 3)], deadline)
            .map_err(|_| DeviceError::Faulted)
    }

    fn write_pixels(
        &mut self,
        window: Window,
        pixels: PixelSource<'_>,
        deadline: u32,
    ) -> Result<()> {
        let range = |start: u16, end: u16| {
            let [a, b] = start.to_be_bytes();
            let [c, d] = end.to_be_bytes();
            [a, b, c, d]
        };
        self.transport
            .command(0x2a, &range(window.x(), window.right()), deadline)?;
        self.transport
            .command(0x2b, &range(window.y(), window.bottom()), deadline)?;
        self.transport.write_pixels(0x2c, pixels, deadline)
    }

    fn sleep(&mut self, deadline: u32) -> Result<()> {
        let mut sleep = || {
            self.transport.set_backlight(false, deadline)?;
            self.transport.command(0x28, &[], deadline)?;
            self.transport.command(0x10, &[], deadline)?;
            (self.delay_ms)(120, deadline)
        };
        sleep().map_err(|_| DeviceError::Faulted)
    }

    fn wake(&mut self, deadline: u32) -> Result<()> {
        self.display_on(deadline).map_err(|_| DeviceError::Faulted)
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::display::Rgb565;
    use std::vec::Vec;

    #[derive(Default)]
    struct Transport(Vec<(u16, Vec<u8>)>);

    impl LcdTransport for Transport {
        fn command(&mut self, command: u16, bytes: &[u8], deadline: u32) -> Result<()> {
            assert_eq!(deadline, 500);
            self.0.push((command, bytes.to_vec()));
            Ok(())
        }
        fn read(&mut self, _: u16, _: &mut [u8], _: u32) -> Result<()> {
            panic!("write path must not depend on readback")
        }
        fn write_pixels(
            &mut self,
            command: u16,
            pixels: PixelSource<'_>,
            deadline: u32,
        ) -> Result<()> {
            assert_eq!(pixels, PixelSource::Slice(&[Rgb565::RED, Rgb565::GREEN]));
            self.command(command, &[], deadline)
        }
        fn set_reset(&mut self, _: bool, _: u32) -> Result<()> {
            panic!("board reset is shared")
        }
        fn set_backlight(&mut self, enabled: bool, deadline: u32) -> Result<()> {
            self.command(0x100, &[u8::from(enabled)], deadline)
        }
        fn recover(&mut self, deadline: u32) -> Result<()> {
            self.command(0x101, &[], deadline)
        }
    }

    #[test]
    fn initializes_and_writes_an_inclusive_rgb565_window_without_readback() {
        let mut panel = Ili9341::new(
            Transport::default(),
            |ms, deadline| {
                assert_eq!((ms, deadline), (120, 500));
                Ok(())
            },
            true,
        );
        assert_eq!(panel.initialize(Orientation::Deg0, 500), Ok(None));
        panel
            .write_pixels(
                Window::new(3, 260, 2, 1).unwrap(),
                PixelSource::Slice(&[Rgb565::RED, Rgb565::GREEN]),
                500,
            )
            .unwrap();
        panel.deinitialize(500).unwrap();
        let expected: &[(u16, &[u8])] = &[
            (0x100, &[0]),
            (0x01, &[]),
            (0x3a, &[0x55]),
            (0x36, &[0x48]),
            (0x11, &[]),
            (0x29, &[]),
            (0x100, &[1]),
            (0x2a, &[0, 3, 0, 4]),
            (0x2b, &[1, 4, 1, 4]),
            (0x2c, &[]),
            (0x100, &[0]),
            (0x28, &[]),
            (0x101, &[]),
        ];
        assert!(
            panel
                .transport
                .0
                .iter()
                .map(|(cmd, bytes)| (*cmd, bytes.as_slice()))
                .eq(expected.iter().copied())
        );
    }
}
