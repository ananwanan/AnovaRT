// SPDX-License-Identifier: Apache-2.0
//! Pin-safe M11 diagnostic on the real scheduler, device registry and IPC.

use super::{
    device_validation::{Driver, MODEL, unregister},
    metrics, reclaim, runtime, spawn,
};
use crate::m2::ticks;
use anova_board::{Led, memory, usart::Usart1};
use anova_device::{
    Access, Device, DeviceCapabilities, DeviceClass, DeviceError, DeviceHandle, DeviceInfo,
    DeviceName, DeviceState, Request, Resource, Result,
    display::{
        Dimensions, Display, DisplayDevice, LcdController, Orientation, PIXEL_CAT, PIXEL_CAT_SIZE,
        PixelSource, Rect, Rgb565, Window,
    },
    touch::{
        Calibration, CalibrationSession, CalibrationStep, ContactState, EventSink, RawTouchPoint,
        RawTouchSample, SampleFilter, TouchDevice, TouchEvent, TouchEventKind, TouchEvents,
        TouchPoint, TouchSample, TouchWait,
    },
};
use core::{
    fmt,
    fmt::Write,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use runtime::{
    m7::{Error as QueueError, Queue, Timeout},
    sync::{Mutex, Semaphore},
};

const SURFACE: Dimensions = Dimensions::new(240, 320);
const OPERATION_TICKS: u32 = 1000;
const COLORS: [Rgb565; 8] = [
    Rgb565::RED,
    Rgb565::GREEN,
    Rgb565::BLUE,
    Rgb565::WHITE,
    Rgb565::BLACK,
    Rgb565::YELLOW,
    Rgb565::CYAN,
    Rgb565::MAGENTA,
];
// A diagnostic-only key outside the board's hardware peripheral namespace.
const MODEL_RESOURCE: &[Request] = &[Request::exclusive(Resource::Peripheral(0xff11))];
static HEARTBEAT: Mutex<Option<Led>> = Mutex::new(None);
static WORK: Mutex<Option<WorkerJob>> = Mutex::new(None);
static PIXELS: AtomicU32 = AtomicU32::new(0);
static FULL_COLORS: AtomicU32 = AtomicU32::new(0);
static CONTENTION: AtomicU32 = AtomicU32::new(0);

fn deadline() -> u32 {
    ticks().wrapping_add(OPERATION_TICKS)
}

fn check(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(DeviceError::Io)
}

fn report(uart: &mut Option<Usart1>, args: fmt::Arguments<'_>) {
    if let Some(uart) = uart {
        let _ = writeln!(uart, "[M11] {args}\r");
    }
}

struct ModelPanel {
    active: bool,
    asleep: bool,
    orientation: Orientation,
    fail_init: bool,
}

impl ModelPanel {
    fn check_deadline(until: u32) -> Result<()> {
        if anova_kernel::time::Deadline::at(until).remaining(ticks()) == 0 {
            Err(DeviceError::Timeout)
        } else {
            Ok(())
        }
    }

    fn new(fail_init: bool) -> Self {
        Self {
            active: false,
            asleep: false,
            orientation: Orientation::Deg0,
            fail_init,
        }
    }
}

impl LcdController for ModelPanel {
    fn initialize(&mut self, orientation: Orientation, until: u32) -> Result<Option<u32>> {
        Self::check_deadline(until)?;
        self.active = true;
        self.orientation = orientation;
        if core::mem::take(&mut self.fail_init) {
            Err(DeviceError::Io)
        } else {
            Ok(None)
        }
    }

    fn deinitialize(&mut self, until: u32) -> Result<()> {
        Self::check_deadline(until)?;
        self.active = false;
        self.asleep = false;
        Ok(())
    }

    fn set_orientation(&mut self, orientation: Orientation, until: u32) -> Result<()> {
        Self::check_deadline(until)?;
        self.orientation = orientation;
        Ok(())
    }

    fn write_pixels(&mut self, window: Window, pixels: PixelSource<'_>, until: u32) -> Result<()> {
        Self::check_deadline(until)?;
        let Dimensions { width, height } = self.orientation.dimensions(SURFACE);
        check(self.active && !self.asleep && window.right() < width && window.bottom() < height)?;
        let count = match pixels {
            PixelSource::Slice(pixels) => {
                u32::try_from(pixels.len()).map_err(|_| DeviceError::InvalidArgument)?
            }
            PixelSource::Repeat { count, color } => {
                if window.width() == width && window.height() == height {
                    let index = COLORS
                        .iter()
                        .position(|&known| known == color)
                        .ok_or(DeviceError::Io)?;
                    FULL_COLORS.fetch_or(1 << index, Relaxed);
                }
                count
            }
        };
        check(count == window.pixel_count())?;
        PIXELS.fetch_add(count, Relaxed);
        Ok(())
    }

    fn sleep(&mut self, until: u32) -> Result<()> {
        Self::check_deadline(until)?;
        self.asleep = true;
        Ok(())
    }

    fn wake(&mut self, until: u32) -> Result<()> {
        Self::check_deadline(until)?;
        self.asleep = false;
        Ok(())
    }
}

pub(super) struct DiagnosticDisplay(Display<ModelPanel>);

impl DiagnosticDisplay {
    fn new(fail_init: bool) -> Self {
        Self(Display::new(ModelPanel::new(fail_init), SURFACE))
    }
}

impl Device for DiagnosticDisplay {
    fn init(&mut self) -> Result<()> {
        self.0.initialize(deadline()).map(|_| ())
    }

    fn deinit(&mut self) -> Result<()> {
        self.0.deinitialize(deadline())
    }

    fn display(&mut self) -> Option<&mut dyn DisplayDevice> {
        Some(&mut self.0)
    }
}

fn queue_error(error: QueueError) -> DeviceError {
    match error {
        QueueError::Full | QueueError::Empty => DeviceError::WouldBlock,
        QueueError::Timeout => DeviceError::Timeout,
        QueueError::Cancelled => DeviceError::Cancelled,
        QueueError::InvalidCapacity | QueueError::InvalidTimeout => DeviceError::InvalidArgument,
        QueueError::InvalidContext => DeviceError::PermissionDenied,
        QueueError::InvalidHandle => DeviceError::InvalidHandle,
        QueueError::InvalidTask => DeviceError::InvalidState,
        QueueError::CapacityExceeded => DeviceError::CapacityExhausted,
    }
}

#[derive(Clone, Copy)]
pub(super) struct DiagnosticTouch(Queue);

impl EventSink for DiagnosticTouch {
    fn try_send(&mut self, event: TouchEvent) -> Result<()> {
        self.0.try_send(event.to_message()).map_err(queue_error)
    }
}

impl TouchDevice for DiagnosticTouch {
    fn read_event(&mut self, wait: TouchWait) -> Result<TouchEvent> {
        let message = match wait {
            TouchWait::NoWait => self.0.try_receive(),
            TouchWait::Ticks(ticks) => self.0.receive(Timeout::Ticks(ticks)),
        };
        TouchEvent::from_message(message.map_err(queue_error)?)
    }
}

impl Device for DiagnosticTouch {
    fn init(&mut self) -> Result<()> {
        self.0.status().map(|_| ()).map_err(queue_error)
    }

    fn deinit(&mut self) -> Result<()> {
        check(self.0.status().map_err(queue_error)?.is_empty())
    }

    fn touch(&mut self) -> Option<&mut dyn TouchDevice> {
        Some(self)
    }
}

struct WorkerJob {
    display: DeviceHandle,
    touch: DiagnosticTouch,
    begin: Semaphore,
    resume: Semaphore,
    calibration: Calibration,
}

fn synthetic_raw(point: TouchPoint) -> RawTouchPoint {
    RawTouchPoint {
        x: 100 + point.x * 4,
        y: 200 + point.y * 5,
    }
}

fn synthetic_sample(filter: &SampleFilter, point: TouchPoint) -> TouchSample {
    let raw = synthetic_raw(point);
    let contact = |x, y| {
        TouchSample::Contact(RawTouchSample {
            point: RawTouchPoint { x, y },
            pressure: Some(50),
        })
    };
    filter.filter(&[
        contact(raw.x - 1, raw.y + 1),
        contact(raw.x, raw.y),
        contact(raw.x + 1, raw.y - 1),
        contact(4095, 4095),
        TouchSample::Invalid,
    ])
}

fn sample_filter() -> Result<SampleFilter> {
    SampleFilter::new(RawTouchPoint { x: 4095, y: 4095 }, 4, Some(20))
}

fn calibrate(display: DeviceHandle) -> Result<Calibration> {
    let filter = sample_filter()?;
    let mut calibration = Calibration::new(SURFACE)?;
    let mut session = CalibrationSession::new(SURFACE, 2)?;
    for _ in 0..5 {
        let CalibrationStep::AwaitContact(target) = session.step() else {
            return Err(DeviceError::Io);
        };
        MODEL.with_display(display, |panel| {
            panel.fill_rect(
                Rect::new(i32::from(target.x) - 2, i32::from(target.y) - 2, 5, 5),
                Rgb565::WHITE,
                deadline(),
            )
        })?;
        let noise = filter.filter(&[TouchSample::Invalid; 5]);
        check(session.observe(noise, &mut calibration)? == CalibrationStep::AwaitContact(target))?;
        check(
            session.observe(synthetic_sample(&filter, target), &mut calibration)?
                == CalibrationStep::AwaitRelease(target),
        )?;
        let release = filter.filter(&[TouchSample::Released; 5]);
        session.observe(release, &mut calibration)?;
    }
    let CalibrationStep::Passed(errors) = session.step() else {
        return Err(DeviceError::Io);
    };
    check(errors.iter().all(|error| error.x == 0 && error.y == 0))?;
    let probe = synthetic_raw(TouchPoint { x: 8, y: 16 });
    check(calibration.map(probe, Orientation::Deg90)? == (TouchPoint { x: 16, y: 231 }))?;
    Ok(calibration)
}

extern "C" fn touch_worker(_: u32) {
    let WorkerJob {
        display,
        mut touch,
        begin,
        resume,
        calibration,
    } = WORK.lock().unwrap().take().unwrap();
    begin.take(Timeout::Ticks(OPERATION_TICKS)).unwrap();
    assert_eq!(
        MODEL.with_display(display, |_| Ok(())),
        Err(DeviceError::Busy)
    );
    CONTENTION.store(1, Relaxed);

    let mut events = TouchEvents::new(1).unwrap();
    let filter = sample_filter().unwrap();
    let mapped_contact = |point| {
        let TouchSample::Contact(sample) = synthetic_sample(&filter, point) else {
            panic!("synthetic touch filtered unexpectedly");
        };
        ContactState::Pressed(calibration.map(sample.point, Orientation::Deg0).unwrap())
    };
    for (index, state) in [
        mapped_contact(TouchPoint { x: 8, y: 16 }),
        mapped_contact(TouchPoint { x: 12, y: 20 }),
        ContactState::Released,
    ]
    .into_iter()
    .enumerate()
    {
        events
            .observe(state, u32::MAX.wrapping_add(index as u32), &mut touch)
            .unwrap();
    }
    assert_eq!(events.stats().dropped, 0);
    resume.take(Timeout::Ticks(OPERATION_TICKS)).unwrap();
    // This delay makes the controller block on actual IPC before release is retried.
    runtime::sleep_ticks(2).unwrap();
    events.flush(&mut touch).unwrap();
    let mut led = HEARTBEAT.lock().unwrap();
    led.as_mut().unwrap().set(false);
}

fn panel_workload(display: &mut dyn DisplayDevice, begin: Semaphore) -> Result<[u32; 3]> {
    let pixel = Rect::new(0, 0, 1, 1);
    check(display.fill_rect(pixel, Rgb565::BLACK, ticks()) == Err(DeviceError::Timeout))?;
    display.sleep(deadline())?;
    check(display.fill_rect(pixel, Rgb565::BLACK, deadline()) == Err(DeviceError::InvalidState))?;
    display.wake(deadline())?;
    let started = metrics::cycle_time();
    display.clear(COLORS[0], deadline())?;
    let clear = metrics::cycle_time().wrapping_sub(started);
    // The higher-priority touch worker runs while this device loan is active.
    begin.give().map_err(|_| DeviceError::Io)?;
    check(CONTENTION.load(Relaxed) == 1)?;
    for &color in &COLORS[1..] {
        display.clear(color, deadline())?;
    }
    display.draw_pixel(0, 0, Rgb565::WHITE, deadline())?;
    display.draw_line((-2, 0), (239, 0), Rgb565::GREEN, deadline())?;
    display.draw_line((239, 0), (239, 319), Rgb565::BLUE, deadline())?;
    display.draw_line((0, 0), (239, 319), Rgb565::RED, deadline())?;
    display.draw_rect(Rect::new(-4, 303, 20, 24), Rgb565::YELLOW, deadline())?;
    let started = metrics::cycle_time();
    display.fill_rect(Rect::new(16, 16, 32, 32), Rgb565::BLACK, deadline())?;
    let tile = metrics::cycle_time().wrapping_sub(started);
    for (i, line) in [
        "AnovaRT",
        "M11 LCD and Touch",
        "STM32F103ZET6",
        "ARM Cortex-M3",
        "Display Ready",
    ]
    .into_iter()
    .enumerate()
    {
        display.draw_text(
            4,
            8 + i as i32 * 10,
            line,
            Rgb565::WHITE,
            Rgb565::BLACK,
            deadline(),
        )?;
    }
    let started = metrics::cycle_time();
    display.draw_bitmap(
        Rect::new(32, 64, PIXEL_CAT_SIZE, PIXEL_CAT_SIZE),
        &PIXEL_CAT,
        deadline(),
    )?;
    let bitmap = metrics::cycle_time().wrapping_sub(started);
    for (orientation, bounds) in [
        (Orientation::Deg90, Dimensions::new(320, 240)),
        (Orientation::Deg180, SURFACE),
        (Orientation::Deg270, Dimensions::new(320, 240)),
        (Orientation::Deg0, SURFACE),
    ] {
        display.set_orientation(orientation, deadline())?;
        check(display.dimensions() == bounds)?;
        display.draw_pixel(
            i32::from(bounds.width - 1),
            i32::from(bounds.height - 1),
            Rgb565::GREEN,
            deadline(),
        )?;
    }
    check(PIXELS.load(Relaxed) > 8 * u32::from(SURFACE.width) * u32::from(SURFACE.height))?;
    check(FULL_COLORS.load(Relaxed) == (1 << COLORS.len()) - 1)?;
    Ok([clear, tile, bitmap])
}

fn info(name: &str, class: DeviceClass, capabilities: DeviceCapabilities) -> Result<DeviceInfo> {
    Ok(DeviceInfo {
        name: DeviceName::new(name)?,
        class,
        capabilities,
    })
}

fn validate(uart: &mut Option<Usart1>) -> Result<()> {
    let lcd_info = info("lcd0", DeviceClass::Display, DeviceCapabilities::DISPLAY)?;
    let touch_info = info("touch0", DeviceClass::Input, DeviceCapabilities::TOUCH)?;
    let touch = DiagnosticTouch(Queue::new(2).map_err(queue_error)?);
    let before = MODEL
        .0
        .with(|table| (table.len(), table.resource_usage()))?;
    let lcd = MODEL.0.with(|table| {
        table.register(
            lcd_info,
            Driver::Lcd(DiagnosticDisplay::new(true)),
            MODEL_RESOURCE,
        )
    })??;
    check(
        MODEL.0.with(|table| {
            table.register(lcd_info, Driver::Lcd(DiagnosticDisplay::new(false)), &[])
        })? == Err(DeviceError::AlreadyExists),
    )?;
    check(MODEL.init(lcd) == Err(DeviceError::Io))?;
    check(MODEL.0.with(|table| table.get_state(lcd))?? == DeviceState::Registered)?;
    check(MODEL.0.with(|table| table.resource_usage())? == before.1)?;
    MODEL.init(lcd)?;
    let display = MODEL.open(lcd)?;
    check(MODEL.open(lcd) == Err(DeviceError::ResourceBusy))?;

    let input = MODEL
        .0
        .with(|table| table.register(touch_info, Driver::Touch(touch), MODEL_RESOURCE))??;
    check(MODEL.init(input) == Err(DeviceError::ResourceConflict))?;
    unregister(input)?;
    let input = MODEL
        .0
        .with(|table| table.register(touch_info, Driver::Touch(touch), &[]))??;
    MODEL.init(input)?;
    let reader = MODEL.open(input)?;
    check(MODEL.read_touch(display, TouchWait::NoWait) == Err(DeviceError::Unsupported))?;
    check(MODEL.read_touch(reader, TouchWait::NoWait) == Err(DeviceError::WouldBlock))?;
    check(MODEL.read_touch(reader, TouchWait::Ticks(2)) == Err(DeviceError::Timeout))?;

    let calibration = calibrate(display)?;
    report(
        uart,
        format_args!(
            "TOUCH CALIBRATION MODEL PASS five-targets held-out-error=0,0 rotation and rejection"
        ),
    );
    let begin = Semaphore::new(0, 1).map_err(|_| DeviceError::Io)?;
    let resume = Semaphore::new(0, 1).map_err(|_| DeviceError::Io)?;
    *WORK.lock().map_err(|_| DeviceError::Io)? = Some(WorkerJob {
        display,
        touch,
        begin,
        resume,
        calibration,
    });
    let worker = spawn(0, 1, touch_worker, 0);
    let [clear, tile, bitmap] =
        MODEL.with_display(display, |driver| panel_workload(driver, begin))?;
    report(
        uart,
        format_args!(
            "DISPLAY MODEL PASS colors geometry text bitmap partial orientation sleep-wake timeout pixels={}",
            PIXELS.load(Relaxed)
        ),
    );
    if metrics::stamp().is_some() {
        report(
            uart,
            format_args!(
                "DISPLAY MODEL CYCLES samples=1 clear={clear} tile32={tile} bitmap={bitmap}"
            ),
        );
    }

    for (kind, point, tick) in [
        (TouchEventKind::Down, TouchPoint { x: 8, y: 16 }, u32::MAX),
        (TouchEventKind::Move, TouchPoint { x: 12, y: 20 }, 0),
    ] {
        let event = MODEL.read_touch(reader, TouchWait::NoWait)?;
        check((event.kind, event.point, event.tick) == (kind, point, tick))?;
    }
    resume.give().map_err(|_| DeviceError::Io)?;
    let began = ticks();
    let up = MODEL.read_touch(reader, TouchWait::Ticks(20))?;
    let waited = ticks().wrapping_sub(began);
    check(
        up.kind == TouchEventKind::Up && up.point == (TouchPoint { x: 12, y: 20 }) && up.tick == 1,
    )?;
    MODEL.with_display(display, |panel| {
        panel.draw_line(
            (8, 16),
            (i32::from(up.point.x), i32::from(up.point.y)),
            Rgb565::CYAN,
            deadline(),
        )
    })?;
    check(MODEL.read_touch(reader, TouchWait::NoWait) == Err(DeviceError::WouldBlock))?;
    reclaim(worker);
    check(runtime::consistent())?;
    report(
        uart,
        format_args!(
            "TOUCH M7 IPC PASS down move up queue-full-retry tick-wrap blocking-wait-ticks={waited}"
        ),
    );

    MODEL.close(display)?;
    check(MODEL.with_display(display, |_| Ok(())) == Err(DeviceError::InvalidHandle))?;
    MODEL.deinit(lcd)?;
    unregister(lcd)?;
    MODEL.close(reader)?;
    check(MODEL.read_touch(reader, TouchWait::NoWait) == Err(DeviceError::InvalidHandle))?;
    MODEL.deinit(input)?;
    unregister(input)?;
    check(
        MODEL
            .0
            .with(|table| (table.len(), table.resource_usage()))?
            == before,
    )?;
    report(
        uart,
        format_args!(
            "DEVICE REGISTRY PASS init-rollback resource-conflict duplicate stale-handle cleanup"
        ),
    );
    report(
        uart,
        format_args!(
            "CONCURRENCY PASS higher-priority worker entered while display loan was active"
        ),
    );
    Ok(())
}

pub(super) fn run(mut led: Led, uart: &mut Option<Usart1>, hclk: u32) -> Led {
    report(uart, format_args!("START software diagnostics"));
    report(
        uart,
        format_args!(
            "CLOCK {hclk} Hz HEAP={}",
            if cfg!(feature = "heap-tlsf") {
                "TLSF"
            } else {
                "none"
            }
        ),
    );
    let regions = memory::regions();
    report(
        uart,
        format_args!(
            "MEMORY heap-reserved={} framebuffer=0 touch-queue-capacity=2",
            regions.heap.end - regions.heap.start
        ),
    );
    #[cfg(not(feature = "m11-lcd-probe"))]
    report(
        uart,
        format_args!("LCD PROBE BLOCKED physical probe disabled"),
    );
    #[cfg(not(feature = "m11-touch-probe"))]
    report(
        uart,
        format_args!("TOUCH PROBE BLOCKED physical probe disabled"),
    );
    report(
        uart,
        format_args!("LCD DMA BLOCKED physical transport unavailable"),
    );
    led.set(true);
    *HEARTBEAT.lock().unwrap() = Some(led);
    if let Err(error) = validate(uart) {
        report(uart, format_args!("SUMMARY FAIL software={error:?}"));
        anova_cortex_m::halt();
    }
    let probe = spawn(0, 1, super::probe_controller, 0);
    reclaim(probe);
    let msp = crate::m3::measure_stack(&regions);
    assert!(msp.canary_intact && msp.pointer_valid);
    report(
        uart,
        format_args!(
            "STACK controller-PSP={} worker-PSP={} MSP={}",
            super::CONTROLLER_PEAK.load(Relaxed),
            super::WORKER_PEAK.load(Relaxed),
            msp.peak_used
        ),
    );
    report(
        uart,
        format_args!("SUMMARY BLOCKED software=PASS physical=BLOCKED visual=PENDING"),
    );
    HEARTBEAT.lock().unwrap().take().unwrap()
}
