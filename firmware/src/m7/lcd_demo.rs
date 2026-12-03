// SPDX-License-Identifier: Apache-2.0
use super::{Driver, MODEL, Probe, lcd_probe};
use crate::m7::{metrics, reclaim, spawn};
use crate::{m2::ticks, m7::runtime};
use anova_board::usart::Usart1;
use anova_device::{
    Access, DeviceCapabilities, DeviceClass, DeviceError, DeviceInfo, DeviceName, Result,
    display::{
        Display, DisplayDevice, Ili9341, LcdTransport, Orientation, PIXEL_CAT, PixelSource, Rect,
        Rgb565,
    },
};
use anova_kernel::time::Deadline;
use core::{
    fmt::Write,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

static PIXEL_WRITE_ACTIVE: AtomicBool = AtomicBool::new(false);
static WORKER_DURING_WRITE: AtomicBool = AtomicBool::new(false);

extern "C" fn refresh_observer(_: u32) {
    runtime::sleep_ticks(2).unwrap();
    WORKER_DURING_WRITE.store(PIXEL_WRITE_ACTIVE.load(Relaxed), Relaxed);
}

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
        PIXEL_WRITE_ACTIVE.store(true, Relaxed);
        let result = (|| {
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
        })();
        PIXEL_WRITE_ACTIVE.store(false, Relaxed);
        result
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

fn phase(uart: &mut Option<Usart1>, label: &str) -> Result<()> {
    if let Some(uart) = uart {
        writeln!(uart, "[M11] LCD STAGE {label} hold_ms=3000\r").map_err(|_| DeviceError::Io)?;
    }
    delay(3000, ticks().wrapping_add(4000))
}

#[derive(Default)]
struct PollTiming {
    samples: u32,
    min: u32,
    max: u32,
    total: u64,
}

impl PollTiming {
    fn record<T>(&mut self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let start = metrics::stamp();
        let value = operation()?;
        if let (Some(start), Some(end)) = (start, metrics::stamp()) {
            let elapsed = end.wrapping_sub(start);
            self.min = if self.samples == 0 {
                elapsed
            } else {
                self.min.min(elapsed)
            };
            self.max = self.max.max(elapsed);
            self.total += u64::from(elapsed);
            self.samples += 1;
        }
        Ok(value)
    }

    fn report(&self, uart: &mut Option<Usart1>, workload: &str, pixels: u32) -> Result<()> {
        if let Some(uart) = uart {
            if self.samples == 0 {
                writeln!(uart, "[M11] LCD POLL {workload} pixels={pixels} cycles=unavailable samples=0\r")
            } else {
                writeln!(
                    uart,
                    "[M11] LCD POLL {workload} pixels={pixels} cycles_min={} mean={} max={} samples={}\r",
                    self.min, self.total / u64::from(self.samples), self.max, self.samples,
                )
            }
            .map_err(|_| DeviceError::Io)?;
        }
        Ok(())
    }
}

fn stages(display: &mut dyn DisplayDevice, uart: &mut Option<Usart1>) -> Result<()> {
    let deadline = || ticks().wrapping_add(2500);
    WORKER_DURING_WRITE.store(false, Relaxed);
    let worker = spawn(0, 1, refresh_observer, 0);
    let result = display.clear(Rgb565::BLACK, deadline());
    let preempted = WORKER_DURING_WRITE.load(Relaxed);
    reclaim(worker);
    result?;
    if let Some(uart) = uart {
        let status = if preempted { "PASS" } else { "PENDING" };
        writeln!(
            uart,
            "[M11] LCD PREEMPT {status} worker_inside_pixel_write={preempted}\r"
        )
        .map_err(|_| DeviceError::Io)?;
    }

    let colors = [
        ("RED F800", Rgb565::RED),
        ("GREEN 07E0", Rgb565::GREEN),
        ("BLUE 001F", Rgb565::BLUE),
        ("WHITE FFFF", Rgb565::WHITE),
        ("BLACK 0000", Rgb565::BLACK),
        ("YELLOW FFE0", Rgb565::YELLOW),
        ("CYAN 07FF", Rgb565::CYAN),
        ("MAGENTA F81F", Rgb565::MAGENTA),
    ];
    let mut full = PollTiming::default();
    for (label, color) in colors {
        full.record(|| display.clear(color, deadline()))?;
        phase(uart, label)?;
    }
    full.report(uart, "full-fill", 240 * 320)?;

    let until = deadline();
    display.clear(Rgb565::BLACK, until)?;
    display.draw_text(
        20,
        24,
        "AnovaRT M11 0123456789",
        Rgb565::WHITE,
        Rgb565::BLACK,
        until,
    )?;
    display.draw_pixel(20, 52, Rgb565::WHITE, until)?;
    display.draw_line((24, 60), (96, 60), Rgb565::RED, until)?;
    display.draw_line((24, 68), (24, 128), Rgb565::GREEN, until)?;
    display.draw_line((32, 68), (96, 128), Rgb565::CYAN, until)?;
    display.draw_rect(Rect::new(100, 140, 40, 40), Rgb565::WHITE, until)?;
    let tile = Rect::new(104, 144, 32, 32);
    let mut bitmap = PollTiming::default();
    for _ in 0..8 {
        bitmap.record(|| display.draw_bitmap(tile, &PIXEL_CAT, deadline()))?;
    }
    bitmap.report(uart, "bitmap", 1024)?;
    phase(uart, "GEOMETRY TEXT CAT")?;

    let mut fill = PollTiming::default();
    for _ in 0..8 {
        fill.record(|| display.fill_rect(tile, Rgb565::YELLOW, deadline()))?;
    }
    fill.report(uart, "tile-fill", 1024)?;
    display.fill_rect(Rect::new(20, 24, 0, 12), Rgb565::BLUE, deadline())?;
    display.fill_rect(Rect::new(-8, 190, 20, 16), Rgb565::GREEN, deadline())?;
    display.draw_bitmap(Rect::new(224, 208, 32, 32), &PIXEL_CAT, deadline())?;
    phase(uart, "PARTIAL YELLOW TILE LEFT GREEN CLIP RIGHT HALF CAT")?;

    for (orientation, label) in [
        (Orientation::Deg0, "ROTATION 0"),
        (Orientation::Deg90, "ROTATION 90"),
        (Orientation::Deg180, "ROTATION 180"),
        (Orientation::Deg270, "ROTATION 270"),
    ] {
        let until = deadline();
        display.set_orientation(orientation, until)?;
        display.clear(Rgb565::BLACK, until)?;
        let size = display.dimensions();
        display.draw_rect(size.bounds(), Rgb565::WHITE, until)?;
        display.fill_rect(Rect::new(2, 2, 12, 12), Rgb565::RED, until)?;
        display.fill_rect(
            Rect::new(
                i32::from(size.width) - 14,
                i32::from(size.height) - 14,
                12,
                12,
            ),
            Rgb565::BLUE,
            until,
        )?;
        display.draw_text(20, 24, label, Rgb565::WHITE, Rgb565::BLACK, until)?;
        phase(uart, label)?;
    }
    display.sleep(deadline())?;
    phase(uart, "SLEEP BACKLIGHT OFF")?;
    display.wake(deadline())?;
    phase(uart, "WAKE ROTATION 270 BACKLIGHT ON")
}

pub(super) unsafe fn draw(uart: &mut Option<Usart1>) -> Result<()> {
    // SAFETY: The caller owns the complete board route for this scoped demo.
    unsafe {
        lcd_probe::with_display_bus(|bus, backlight| {
            let panel = Ili9341::new(Transport(bus, backlight), delay, true);
            let mut display = Display::new(panel, Ili9341::<Transport<'_>>::NATIVE);
            let mut init = PollTiming::default();
            let result = (|| {
                init.record(|| display.initialize(ticks().wrapping_add(2500)))?;
                init.report(uart, "init", 0)?;
                stages(&mut display, uart)
            })();
            let cleanup = display.deinitialize(ticks().wrapping_add(250));
            result.and(cleanup)
        })
    }
}

fn run(uart: &mut Option<Usart1>) -> Result<()> {
    let info = DeviceInfo {
        name: DeviceName::new("lcd-demo")?,
        class: DeviceClass::Display,
        capabilities: DeviceCapabilities::NONE,
    };
    let id = MODEL.0.with(|table| {
        table.register(
            info,
            Driver::LcdProbe(Probe::Demo(uart.take())),
            lcd_probe::DISPLAY_REQUESTS,
        )
    })??;
    let result = MODEL.init(id);
    if result.is_ok() {
        MODEL.deinit(id)?;
    }
    let driver = MODEL.0.with(|table| table.unregister(id))??;
    if let Driver::LcdProbe(Probe::Demo(console)) = driver {
        *uart = console;
    }
    result
}

pub(crate) fn report(uart: &mut Option<Usart1>) {
    let result = run(uart);
    if let Some(uart) = uart {
        let _ = writeln!(uart, "[M11] LCD DEMO software={result:?} visual=PENDING\r");
    }
}
