// SPDX-License-Identifier: Apache-2.0
use super::{Driver, MODEL, Probe, lcd_probe};
use crate::{m2::ticks, m7::runtime};
use anova_board::usart::Usart1;
use anova_device::{
    Access, DeviceCapabilities, DeviceClass, DeviceError, DeviceInfo, DeviceName, Result,
    display::{
        Display, DisplayDevice, Ili9341, LcdTransport, PIXEL_CAT, PixelSource, Rect, Rgb565,
    },
};
use anova_kernel::time::Deadline;
use core::fmt::Write;

struct Transport<'a>(
    &'a mut anova_board::lcd_probe::RegisterReads,
    &'a mut anova_board::lcd_probe::SavedPin,
);

fn check(deadline: u32) -> Result<()> {
    if Deadline::at(deadline).remaining(ticks()) == 0 {
        return Err(DeviceError::Timeout);
    }
    Ok(())
}

fn delay(ms: u32, deadline: u32) -> Result<()> {
    if Deadline::at(deadline).remaining(ticks()) <= ms {
        return Err(DeviceError::Timeout);
    }
    runtime::sleep_ticks(ms).map_err(|_| DeviceError::Io)?;
    check(deadline)
}

impl LcdTransport for Transport<'_> {
    fn command(&mut self, command: u16, data: &[u8], deadline: u32) -> Result<()> {
        check(deadline)?;
        self.0.write(true, command);
        for &byte in data {
            self.0.write(false, u16::from(byte));
        }
        Ok(())
    }

    fn read(&mut self, _: u16, _: &mut [u8], _: u32) -> Result<()> {
        Err(DeviceError::Unsupported)
    }

    fn write_pixels(&mut self, command: u16, pixels: PixelSource<'_>, deadline: u32) -> Result<()> {
        self.command(command, &[], deadline)?;
        let mut write = |i: u32, color: Rgb565| {
            if i.is_multiple_of(64) {
                check(deadline)?;
            }
            self.0.write(false, color.raw());
            Ok(())
        };
        match pixels {
            PixelSource::Slice(slice) => {
                for (i, &color) in slice.iter().enumerate() {
                    write(i as u32, color)?;
                }
            }
            PixelSource::Repeat { color, count } => {
                for i in 0..count {
                    write(i, color)?;
                }
            }
        }
        Ok(())
    }

    fn set_reset(&mut self, _: bool, _: u32) -> Result<()> {
        Err(DeviceError::Unsupported)
    }

    fn set_backlight(&mut self, enabled: bool, deadline: u32) -> Result<()> {
        check(deadline)?;
        self.1.set_high(enabled);
        Ok(())
    }

    fn recover(&mut self, _: u32) -> Result<()> {
        Ok(())
    }
}

pub(super) unsafe fn draw() -> Result<()> {
    // SAFETY: The caller owns the complete board route for this scoped demo.
    unsafe {
        lcd_probe::with_display_bus(|bus, backlight| {
            let panel = Ili9341::new(Transport(bus, backlight), delay, true);
            let mut display = Display::new(panel, Ili9341::<Transport<'_>>::NATIVE);
            let deadline = ticks().wrapping_add(2500);
            let result = (|| {
                display.initialize(deadline)?;
                display.clear(Rgb565::from_rgb888(255, 193, 218), deadline)?;
                display.draw_text(
                    20,
                    24,
                    "AnovaRT M11",
                    Rgb565::WHITE,
                    Rgb565::BLACK,
                    deadline,
                )?;
                display.draw_bitmap(Rect::new(104, 144, 32, 32), &PIXEL_CAT, deadline)?;
                delay(5000, ticks().wrapping_add(6000))
            })();
            let cleanup = display.deinitialize(ticks().wrapping_add(250));
            result.and(cleanup)
        })
    }
}

fn run() -> Result<()> {
    let info = DeviceInfo {
        name: DeviceName::new("lcd-demo")?,
        class: DeviceClass::Display,
        capabilities: DeviceCapabilities::NONE,
    };
    let id = MODEL.0.with(|table| {
        table.register(
            info,
            Driver::LcdProbe(Probe(None, true)),
            lcd_probe::DISPLAY_REQUESTS,
        )
    })??;
    let result = MODEL.init(id);
    if result.is_ok() {
        MODEL.deinit(id)?;
    }
    MODEL.0.with(|table| table.unregister(id))??;
    result
}

pub(crate) fn report(uart: &mut Option<Usart1>) {
    let result = run();
    if let Some(uart) = uart {
        let _ = writeln!(uart, "[M11] LCD DEMO software={result:?} visual=PENDING\r");
    }
}
