// SPDX-License-Identifier: Apache-2.0
//! M8 acceptance phase on the M7 controller and one recycled worker.

use super::{CONTROLLER_PEAK, WORKER_PEAK, probe_controller, reclaim, runtime, spawn};
use anova_board::{Led, devices, memory, usart::Usart1};
use anova_cortex_m::{cycles::CycleCounter, interrupt};
use anova_device::{
    Access, CharacterDevice, Claim, Device, DeviceCapabilities as Caps, DeviceClass, DeviceEntry,
    DeviceError as Error, DeviceHandle, DeviceInfo, DeviceName, DeviceState, OutputPin, Registry,
    Request, Resource, ResourceManager, Result, Service,
};
use core::{
    cell::UnsafeCell,
    fmt,
    mem::size_of,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

const DEVICES: usize = 8;
const CLAIMS: usize = 32;
const STRESS: usize = 100_000;
const TEST_REQUESTS: &[Request] = &[
    Request::exclusive(Resource::Dma(1)),
    Request::exclusive(Resource::Gpio { port: 0, pin: 13 }),
];
const MOCK_REQUESTS: &[Request] = &[Request::exclusive(Resource::Dma(1))];
const MOCK_NAME: &str = "mock";

pub(super) enum Driver {
    #[cfg(feature = "m11-lcd-probe")]
    LcdProbe(super::lcd_probe::Probe),
    #[cfg(feature = "m11-touch-probe")]
    TouchProbe(super::touch_probe::Probe),
    #[cfg(feature = "m11")]
    Lcd(super::display_validation::DiagnosticDisplay),
    #[cfg(feature = "m11")]
    Touch(super::display_validation::DiagnosticTouch),
    #[cfg(feature = "m10-shared-bus")]
    Bus(super::shared_bus::BusDriver),
    #[cfg(feature = "confirmed-m9-potentiometer")]
    Pot(devices::potentiometer::Potentiometer),
    Led(devices::LedDevice),
    Console(devices::ConsoleDevice),
    Mock {
        init: Result<()>,
        cleanup: Result<()>,
        compete: bool,
    },
}

impl Device for Driver {
    fn init(&mut self) -> Result<()> {
        match self {
            #[cfg(feature = "m11-lcd-probe")]
            Self::LcdProbe(driver) => driver.init(),
            #[cfg(feature = "m11-touch-probe")]
            Self::TouchProbe(driver) => driver.init(),
            #[cfg(feature = "m11")]
            Self::Lcd(driver) => driver.init(),
            #[cfg(feature = "m11")]
            Self::Touch(driver) => driver.init(),
            #[cfg(feature = "m10-shared-bus")]
            Self::Bus(driver) => driver.init(),
            Self::Led(driver) => driver.init(),
            #[cfg(feature = "confirmed-m9-potentiometer")]
            Self::Pot(driver) => driver.init(),
            Self::Console(driver) => driver.init(),
            Self::Mock { init, .. } => *init,
        }
    }

    fn deinit(&mut self) -> Result<()> {
        match self {
            #[cfg(feature = "m11-lcd-probe")]
            Self::LcdProbe(driver) => driver.deinit(),
            #[cfg(feature = "m11-touch-probe")]
            Self::TouchProbe(driver) => driver.deinit(),
            #[cfg(feature = "m11")]
            Self::Lcd(driver) => driver.deinit(),
            #[cfg(feature = "m11")]
            Self::Touch(driver) => driver.deinit(),
            #[cfg(feature = "m10-shared-bus")]
            Self::Bus(driver) => driver.deinit(),
            Self::Led(driver) => driver.deinit(),
            #[cfg(feature = "confirmed-m9-potentiometer")]
            Self::Pot(driver) => driver.deinit(),
            Self::Console(driver) => driver.deinit(),
            Self::Mock { cleanup, .. } => *cleanup,
        }
    }

    fn open(&mut self) -> Result<()> {
        if let Self::Mock { compete, .. } = self
            && core::mem::take(compete)
        {
            let worker = spawn(0, 1, compete_open, 0);
            reclaim(worker);
            check(COMPETITION.load(Relaxed) == 1)?;
        }
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        match self {
            #[cfg(feature = "m11-lcd-probe")]
            Self::LcdProbe(_) => Ok(()),
            #[cfg(feature = "m11-touch-probe")]
            Self::TouchProbe(_) => Ok(()),
            #[cfg(feature = "m11")]
            Self::Lcd(_) | Self::Touch(_) => Ok(()),
            #[cfg(feature = "m10-shared-bus")]
            Self::Bus(driver) => driver.close(),
            Self::Led(driver) => driver.close(),
            #[cfg(feature = "confirmed-m9-potentiometer")]
            Self::Pot(driver) => driver.close(),
            Self::Console(driver) => driver.close(),
            Self::Mock { .. } => Ok(()),
        }
    }

    fn character(&mut self) -> Option<&mut dyn CharacterDevice> {
        match self {
            Self::Console(driver) => driver.character(),
            _ => None,
        }
    }

    #[cfg(feature = "confirmed-m9-potentiometer")]
    fn analog_input(&mut self) -> Option<&mut dyn anova_device::AnalogInput> {
        match self {
            Self::Pot(driver) => driver.analog_input(),
            _ => None,
        }
    }

    fn output(&mut self) -> Option<&mut dyn OutputPin> {
        match self {
            Self::Led(driver) => driver.output(),
            _ => None,
        }
    }

    #[cfg(feature = "m11")]
    fn display(&mut self) -> Option<&mut dyn anova_device::display::DisplayDevice> {
        match self {
            Self::Lcd(driver) => driver.display(),
            _ => None,
        }
    }

    #[cfg(feature = "m11")]
    fn touch(&mut self) -> Option<&mut dyn anova_device::touch::TouchDevice> {
        match self {
            Self::Touch(driver) => driver.touch(),
            _ => None,
        }
    }

    #[cfg(feature = "m10-shared-bus")]
    fn spi(&mut self) -> Option<&mut dyn anova_device::SpiBus> {
        match self {
            Self::Bus(driver) => driver.spi(),
            _ => None,
        }
    }

    #[cfg(feature = "m10-shared-i2c")]
    fn i2c(&mut self) -> Option<&mut dyn anova_device::I2cBus> {
        match self {
            Self::Bus(driver) => driver.i2c(),
            _ => None,
        }
    }
}

type Table = Registry<Driver, DEVICES, CLAIMS>;
pub(super) struct BoardAccess(UnsafeCell<Table>);

// SAFETY: Single-core Thread Mode shares the table only inside PRIMASK
// sections. There are no ISR, NMI or fault-handler table accesses. The
// access closure cannot return references into the table.
unsafe impl Sync for BoardAccess {}

pub(super) static MODEL: Service<BoardAccess> = Service(BoardAccess(UnsafeCell::new(Table::new())));
static MAX_MASKED: AtomicU32 = AtomicU32::new(0);
static MASKED_SAMPLES: AtomicU32 = AtomicU32::new(0);
static MEASURE: AtomicU32 = AtomicU32::new(0);
static COMPETITION: AtomicU32 = AtomicU32::new(0);

impl Access<Driver, DEVICES, CLAIMS> for BoardAccess {
    fn with<T>(&self, operation: impl FnOnce(&mut Table) -> T) -> Result<T> {
        if interrupt::in_interrupt_context()
            || !interrupt::interrupts_enabled()
            || interrupt::basepri() != 0
        {
            return Err(Error::PermissionDenied);
        }
        Ok(interrupt::critical_section(|| {
            let start = masked_start();
            // SAFETY: Access is exclusively guarded by PRIMASK on this core.
            let value = operation(unsafe { &mut *self.0.get() });
            masked_finish(start);
            value
        }))
    }
}

#[inline(never)]
fn masked_start() -> Option<u32> {
    (MEASURE.load(Relaxed) != 0).then(super::metrics::cycle_time)
}

#[inline(never)]
fn masked_finish(start: Option<u32>) {
    if let Some(start) = start {
        MAX_MASKED.fetch_max(super::metrics::cycle_time().wrapping_sub(start), Relaxed);
        MASKED_SAMPLES.fetch_add(1, Relaxed);
    }
}

#[unsafe(no_mangle)]
static M8_STATUS: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
static M8_LAYOUT: [u32; 7] = [
    DEVICES as u32,
    CLAIMS as u32,
    size_of::<Table>() as u32,
    size_of::<ResourceManager<CLAIMS>>() as u32,
    size_of::<DeviceEntry<Driver>>() as u32,
    size_of::<DeviceHandle>() as u32,
    size_of::<Claim>() as u32,
];

struct Writer(DeviceHandle);

impl fmt::Write for Writer {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let mut bytes = text.as_bytes();
        while !bytes.is_empty() {
            let count = MODEL.write(self.0, bytes).map_err(|_| fmt::Error)?;
            if count == 0 {
                return Err(fmt::Error);
            }
            bytes = &bytes[count..];
        }
        Ok(())
    }
}

fn report(uart: Option<DeviceHandle>, args: fmt::Arguments<'_>) {
    use fmt::Write;
    if let Some(handle) = uart {
        let _ = writeln!(Writer(handle), "[M8] {args}\r");
    }
}

fn check(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error::Io)
}

fn mock_info(name: &str) -> DeviceInfo {
    DeviceInfo {
        name: DeviceName::new(name).unwrap(),
        class: DeviceClass::Other,
        capabilities: Caps::NONE,
    }
}

#[inline(never)]
fn register_mock(driver: Driver, requests: &'static [Request]) -> Result<anova_device::DeviceId> {
    MODEL
        .0
        .with(|t| t.register(mock_info(MOCK_NAME), driver, requests))?
}

#[inline(never)]
pub(super) fn unregister(id: anova_device::DeviceId) -> Result<()> {
    MODEL.0.with(|t| t.unregister(id))??;
    Ok(())
}

#[inline(never)]
fn resources_held(id: anova_device::DeviceId) -> Result<usize> {
    MODEL.0.with(|t| t.resources(id).map(Iterator::count))?
}

fn mock() -> Driver {
    Driver::Mock {
        init: Ok(()),
        cleanup: Ok(()),
        compete: false,
    }
}

extern "C" fn compete_open(_: u32) {
    let result = MODEL
        .0
        .with(|table| table.find_by_name(mock_info(MOCK_NAME).name));
    if let Ok(Ok(id)) = result
        && MODEL.open(id) == Err(Error::Busy)
        && matches!(
            MODEL.0.with(|table| table.unregister(id)),
            Ok(Err(Error::Busy))
        )
    {
        COMPETITION.store(1, Relaxed);
    }
}

fn stress(counter: &CycleCounter, uart: DeviceHandle) -> Result<()> {
    let mut maxima = [0; 5];
    for _ in 0..STRESS {
        let start = counter.read();
        let id = register_mock(mock(), MOCK_REQUESTS)?;
        maxima[0] = maxima[0].max(counter.read().wrapping_sub(start));
        let start = counter.read();
        check(
            MODEL
                .0
                .with(|t| t.find_by_name(mock_info(MOCK_NAME).name))??
                == id,
        )?;
        maxima[1] = maxima[1].max(counter.read().wrapping_sub(start));
        let start = counter.read();
        MODEL.init(id)?;
        maxima[2] = maxima[2].max(counter.read().wrapping_sub(start));
        let start = counter.read();
        let handle = MODEL.open(id)?;
        maxima[3] = maxima[3].max(counter.read().wrapping_sub(start));
        let start = counter.read();
        MODEL.close(handle)?;
        maxima[4] = maxima[4].max(counter.read().wrapping_sub(start));
        check(MODEL.close(handle) == Err(Error::InvalidHandle))?;
        MODEL.deinit(id)?;
        unregister(id)?;
    }
    report(
        Some(uart),
        format_args!(
            "PASS stress rounds={STRESS} max-cycles register={} lookup={} claim-and-init={} open={} close={}",
            maxima[0], maxima[1], maxima[2], maxima[3], maxima[4]
        ),
    );
    Ok(())
}

#[inline(never)]
fn check_resource_capacity() -> Result<()> {
    let mut resources = ResourceManager::<CLAIMS>::new();
    for n in 0..CLAIMS as u16 {
        resources.claim(anova_device::Owner(1), Request::exclusive(Resource::Dma(n)))?;
    }
    check(
        resources.claim(
            anova_device::Owner(1),
            Request::exclusive(Resource::Dma(CLAIMS as u16)),
        ) == Err(Error::CapacityExhausted),
    )?;
    Ok(())
}

fn validate(uart: DeviceHandle, led: DeviceHandle, counter: &CycleCounter) -> Result<()> {
    report(
        Some(uart),
        format_args!("BEGIN registration, conflict and capacity"),
    );
    const UART_ALIAS: &[Request] = &[Request::exclusive(Resource::Mmio {
        start: 0x4001_3804,
        length: 4,
    })];
    let id = register_mock(mock(), UART_ALIAS)?;
    check(MODEL.init(id) == Err(Error::ResourceConflict))?;
    unregister(id)?;
    let id = register_mock(mock(), devices::LED_REQUESTS)?;
    check(MODEL.init(id) == Err(Error::ResourceConflict))?;
    unregister(id)?;
    let baseline = MODEL.0.with(|table| table.resource_usage().0)?;
    check(
        MODEL
            .0
            .with(|t| t.register(devices::led_info(), mock(), &[]))
            .is_ok_and(|r| r == Err(Error::AlreadyExists)),
    )?;
    let id = register_mock(mock(), TEST_REQUESTS)?;
    check(MODEL.open(id) == Err(Error::NotInitialized))?;
    let start = counter.read();
    check(MODEL.init(id) == Err(Error::ResourceConflict))?;
    report(
        Some(uart),
        format_args!(
            "PASS conflict rollback path cycles={}",
            counter.read().wrapping_sub(start)
        ),
    );
    check(MODEL.0.with(|t| t.resource_usage().0)? == baseline)?;
    check(resources_held(id)? == 0)?;
    unregister(id)?;
    MODEL.0.with(|t| {
        // Exercise the configured table capacity without touching hardware.
        let names = ["a", "b", "c", "d", "e", "f"];
        let mut ids = [None; 6];
        for (slot, name) in ids.iter_mut().zip(names) {
            *slot = Some(t.register(mock_info(name), mock(), &[])?);
        }
        check(t.register(mock_info("extra"), mock(), &[]) == Err(Error::RegistryFull))?;
        for id in ids.into_iter().flatten() {
            t.unregister(id)?;
        }
        Ok(())
    })??;
    check_resource_capacity()?;
    report(
        Some(uart),
        format_args!("BEGIN lifecycle, rollback and contention"),
    );
    let id = MODEL.0.with(|t| {
        t.register(
            mock_info(MOCK_NAME),
            Driver::Mock {
                init: Err(Error::Io),
                cleanup: Ok(()),
                compete: false,
            },
            MOCK_REQUESTS,
        )
    })??;
    check(MODEL.init(id) == Err(Error::Io))?;
    check(MODEL.0.with(|t| t.resource_usage().0)? == baseline)?;
    unregister(id)?;
    let id = MODEL.0.with(|t| {
        t.register(
            mock_info(MOCK_NAME),
            Driver::Mock {
                init: Ok(()),
                cleanup: Ok(()),
                compete: true,
            },
            MOCK_REQUESTS,
        )
    })??;
    MODEL.init(id)?;
    let first = MODEL.open(id)?;
    check(MODEL.open(id) == Err(Error::ResourceBusy))?;
    check(MODEL.deinit(id) == Err(Error::InvalidState))?;
    MODEL.close(first)?;
    let second = MODEL.open(id)?;
    check(MODEL.close(first) == Err(Error::InvalidHandle))?;
    MODEL.close(second)?;
    MODEL.deinit(id)?;
    unregister(id)?;
    report(
        Some(uart),
        format_args!("PASS capacity lifecycle contention and initialization rollback"),
    );
    report(Some(uart), format_args!("BEGIN stress rounds={STRESS}"));
    stress(counter, uart)?;
    check(MODEL.0.with(|t| (t.len(), t.resource_usage().0))? == (2, baseline))?;
    report(Some(uart), format_args!("BEGIN fault quarantine and LED"));
    let id = MODEL.0.with(|t| {
        t.register(
            mock_info(MOCK_NAME),
            Driver::Mock {
                init: Err(Error::Io),
                cleanup: Err(Error::Timeout),
                compete: false,
            },
            MOCK_REQUESTS,
        )
    })??;
    check(MODEL.init(id) == Err(Error::Faulted))?;
    check(MODEL.0.with(|t| t.get_state(id))?? == DeviceState::Faulted)?;
    check(resources_held(id)? == 1)?;
    check(MODEL.set_high(uart, false) == Err(Error::Unsupported))?;
    MODEL.set_high(led, false)?;
    runtime::sleep_ticks(500).map_err(|_| Error::Io)?;
    MODEL.set_high(led, true)?;
    report(
        Some(uart),
        format_args!("Send one uppercase U within 120 seconds for echo"),
    );
    let began = crate::m2::ticks();
    loop {
        let mut byte = [0];
        match MODEL.read(uart, &mut byte) {
            Ok(1) if byte == *b"U" => {
                check(MODEL.write(uart, &byte)? == 1)?;
                report(Some(uart), format_args!(" PASS echo"));
                break;
            }
            Ok(1) | Err(Error::WouldBlock) => {}
            Err(error) => return Err(error),
            _ => return Err(Error::Io),
        }
        if crate::m2::ticks().wrapping_sub(began) >= 120_000 {
            return Err(Error::Timeout);
        }
        runtime::sleep_ticks(1).map_err(|_| Error::Io)?;
    }
    Ok(())
}

pub(super) fn run(led: Led, uart: Option<Usart1>, clocks: anova_board::rcc::Clocks) -> ! {
    let hclk = clocks.hclk_hz;
    M8_STATUS.store(1, Relaxed);
    let setup = MODEL
        .0
        .with(|table| {
            table.reserve_system(devices::SYSTEM_RESERVATIONS)?;
            if uart.is_some() {
                table.reserve_system(devices::CONSOLE_RESERVATIONS)?;
            }
            Ok(())
        })
        .and_then(core::convert::identity);
    // SAFETY: The previously initialized PB5 token is moved here. All
    // post-boot GPIOB/RCC configuration is performed by this adapter alone.
    let led_driver = Driver::Led(unsafe { devices::LedDevice::adopt(led) });
    let led_id = setup
        .and_then(|()| {
            MODEL.0.with(|table| {
                table.register(devices::led_info(), led_driver, devices::LED_REQUESTS)
            })?
        })
        .unwrap();
    MODEL.init(led_id).unwrap();
    // Exercise actual GPIO release and reacquisition before the heartbeat.
    MODEL.close(MODEL.open(led_id).unwrap()).unwrap();
    MODEL.deinit(led_id).unwrap();
    MODEL.init(led_id).unwrap();
    let led_handle = MODEL.open(led_id).unwrap();
    let uart = uart.map(|uart| {
        let id = MODEL
            .0
            .with(|table| {
                table.register(
                    devices::console_info(),
                    Driver::Console(devices::ConsoleDevice::adopt(uart)),
                    &[],
                )
            })
            .unwrap()
            .unwrap();
        MODEL.init(id).unwrap();
        MODEL.close(MODEL.open(id).unwrap()).unwrap();
        MODEL.deinit(id).unwrap();
        MODEL.init(id).unwrap();
        MODEL.open(id).unwrap()
    });
    let layout = core::hint::black_box(&M8_LAYOUT);
    report(
        uart,
        format_args!(
            "AnovaRT M8 Device Model HCLK={hclk} heap-tlsf={}",
            cfg!(feature = "heap-tlsf")
        ),
    );
    report(
        uart,
        format_args!(
            "devices={} claims={} registry={} resources={} entry={} handle={} claim={}",
            layout[0], layout[1], layout[2], layout[3], layout[4], layout[5], layout[6],
        ),
    );
    let mut snapshot = [None; DEVICES];
    MODEL
        .0
        .with(|table| {
            for (out, item) in snapshot.iter_mut().zip(table.enumerate()) {
                *out = Some(item);
            }
        })
        .unwrap();
    for (_, info, _) in snapshot.into_iter().flatten() {
        report(uart, format_args!("registered {}", info.name.as_str()));
    }
    let result = match (uart, CycleCounter::probe()) {
        (Some(uart), Some(counter)) => {
            MEASURE.store(1, Relaxed);
            let result = validate(uart, led_handle, &counter);
            MEASURE.store(0, Relaxed);
            result
        }
        (None, _) => Err(Error::NotInitialized),
        (_, None) => Err(Error::Unsupported),
    };
    let probe = spawn(0, 1, probe_controller, 0);
    reclaim(probe);
    let controller_peak = CONTROLLER_PEAK.load(Relaxed);
    let idle = runtime::idle_usage();
    let service = runtime::usage(runtime::m7::service_task().unwrap()).unwrap();
    let msp = crate::m3::measure_stack(&memory::regions());
    report(
        uart,
        format_args!(
            "DWT masked-max={} samples={} stack controller={} worker={} idle={} service={} MSP={}",
            MAX_MASKED.load(Relaxed),
            MASKED_SAMPLES.load(Relaxed),
            controller_peak,
            WORKER_PEAK.load(Relaxed),
            idle.peak_used,
            service.peak_used,
            msp.peak_used
        ),
    );
    if uart.is_none() {
        M8_STATUS.store(0x4d38_5541, Relaxed);
    } else if result.is_ok()
        && [idle, service, msp]
            .iter()
            .all(|s| s.canary_intact && s.pointer_valid)
        && report_pass(uart).is_ok()
    {
        M8_STATUS.store(0x4d38_5041, Relaxed);
    } else {
        report(
            uart,
            format_args!("FAIL validation={result:?} or stack/console reporting"),
        );
        M8_STATUS.store(0x4d38_4641, Relaxed);
    }
    #[cfg(feature = "confirmed-m9-potentiometer")]
    match validate_adc(clocks) {
        Ok((low, high)) => report_m9(
            uart,
            format_args!("[ADC] PASS RAW_MIN={low} RAW_MAX={high} BENCH_COMPARISON=PENDING"),
        ),
        Err(error) => report_m9(uart, format_args!("[ADC] FAIL {error:?}")),
    }
    #[cfg(all(feature = "m9", not(feature = "confirmed-m9-potentiometer")))]
    report_m9(uart, format_args!("[ADC] SKIPPED_UNCONFIRMED"));
    #[cfg(feature = "m9")]
    report_m9(
        uart,
        format_args!("[BUTTON] PHYSICAL_INPUT_PENDING [BUZZER][PWM][TIM] PENDING"),
    );
    loop {
        MODEL.set_high(led_handle, false).unwrap();
        runtime::sleep_ticks(500).unwrap();
        MODEL.set_high(led_handle, true).unwrap();
        runtime::sleep_ticks(500).unwrap();
    }
}

fn report_pass(uart: Option<DeviceHandle>) -> fmt::Result {
    use fmt::Write;
    writeln!(Writer(uart.ok_or(fmt::Error)?), "[M8] PASS\r")
}

#[cfg(feature = "m9")]
fn report_m9(uart: Option<DeviceHandle>, args: fmt::Arguments<'_>) {
    use fmt::Write;
    if let Some(handle) = uart {
        let _ = writeln!(Writer(handle), "[M9]{args}\r");
    }
}

#[cfg(any(feature = "m9-adc-probe", feature = "m9-acceptance"))]
fn open_pot(clocks: anova_board::rcc::Clocks) -> Result<(anova_device::DeviceId, DeviceHandle)> {
    use devices::potentiometer as pot;

    // SAFETY: The V6 schematic connects the on-board pot to 3V3/GND and its
    // ADJ jumper to PC1. This early profile exclusively owns the ADC resources.
    let driver = Driver::Pot(unsafe { pot::Potentiometer::new(clocks) });
    open_registered(pot::info(), driver, pot::REQUESTS)
}

#[cfg(any(
    feature = "m9-adc-probe",
    feature = "m9-acceptance",
    feature = "m10-shared-bus"
))]
pub(super) fn open_registered(
    info: DeviceInfo,
    driver: Driver,
    requests: &'static [Request],
) -> Result<(anova_device::DeviceId, DeviceHandle)> {
    let id = MODEL
        .0
        .with(|table| table.register(info, driver, requests))??;
    if let Err(error) = MODEL.init(id) {
        if error != Error::Faulted {
            unregister(id)?;
        }
        return Err(error);
    }
    match MODEL.open(id) {
        Ok(handle) => Ok((id, handle)),
        Err(error) => {
            MODEL.deinit(id)?;
            unregister(id)?;
            Err(error)
        }
    }
}

#[cfg(feature = "m9-acceptance")]
pub(super) struct AdcStress {
    id: anova_device::DeviceId,
    handle: DeviceHandle,
    conversions: u32,
    error: Option<Error>,
}

#[cfg(feature = "m9-acceptance")]
impl AdcStress {
    pub(super) fn start(clocks: anova_board::rcc::Clocks) -> Result<Self> {
        let (id, handle) = open_pot(clocks)?;
        Ok(Self {
            id,
            handle,
            conversions: 0,
            error: None,
        })
    }

    pub(super) fn sample_batch(&mut self) {
        if self.error.is_some() || self.conversions == 10_000 {
            return;
        }
        for _ in 0..16 {
            match MODEL.sample(self.handle) {
                Ok(0..=4095) => self.conversions += 1,
                Ok(_) => self.error = Some(Error::Io),
                Err(error) => self.error = Some(error),
            }
            if self.error.is_some() {
                break;
            }
        }
    }

    pub(super) fn finish(self) -> Result<(u32, Option<Error>)> {
        MODEL.close(self.handle)?;
        MODEL.deinit(self.id)?;
        unregister(self.id)?;
        Ok((self.conversions, self.error))
    }
}

#[cfg(feature = "m9-adc-probe")]
pub(super) fn run_adc_probe(mut uart: Option<Usart1>, clocks: anova_board::rcc::Clocks) -> ! {
    use core::fmt::Write;

    let (id, handle) = open_pot(clocks).expect("ADC probe initialize and open");
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(
            console,
            "[M9][ADC][PROBE] READY PC1 ADC1_IN11 JUMPER13 CALIBRATED\r"
        );
    }
    let mut minimum = 4095;
    let mut maximum = 0;
    loop {
        let sample = (0..16).try_fold(0u32, |sum, _| {
            MODEL.sample(handle).map(|raw| sum + u32::from(raw))
        });
        match sample {
            Ok(sum) => {
                let average = sum / 16;
                minimum = minimum.min(average);
                maximum = maximum.max(average);
                if let Some(console) = uart.as_mut() {
                    let _ = writeln!(
                        console,
                        "[M9][ADC][PROBE] RAW={average} MIN={minimum} MAX={maximum} NOMINAL_MV_3300={}\r",
                        average * 3300 / 4095
                    );
                }
            }
            Err(error) => {
                if let Some(console) = uart.as_mut() {
                    let _ = writeln!(console, "[M9][ADC][PROBE] FAIL {error:?}\r");
                }
                MODEL.close(handle).expect("ADC probe close");
                MODEL.deinit(id).expect("ADC probe deinit");
                unregister(id).expect("ADC probe unregister");
                anova_cortex_m::halt();
            }
        }
        runtime::sleep_ticks(250).unwrap();
    }
}

#[cfg(feature = "confirmed-m9-potentiometer")]
fn validate_adc(clocks: anova_board::rcc::Clocks) -> Result<(u16, u16)> {
    use devices::potentiometer as pot;
    // SAFETY: The feature represents operator confirmation of jumper 13,
    // valid analog voltage and the safe idle state. The registry owns claims.
    let driver = Driver::Pot(unsafe { pot::Potentiometer::new(clocks) });
    let id = MODEL
        .0
        .with(|table| table.register(pot::info(), driver, pot::REQUESTS))??;
    let result = MODEL.init(id).and_then(|()| {
        let handle = MODEL.open(id)?;
        let readings = (|| {
            let mut low = 4095;
            let mut high = 0;
            for _ in 0..128 {
                let raw = MODEL.sample(handle)?;
                check(raw <= 4095)?;
                low = low.min(raw);
                high = high.max(raw);
                runtime::sleep_ticks(10).map_err(|_| Error::Io)?;
            }
            Ok((low, high))
        })();
        MODEL.close(handle)?;
        readings
    });
    if MODEL.0.with(|table| table.get_state(id))?? == DeviceState::Initialized {
        MODEL.deinit(id)?;
    }
    unregister(id)?;
    result
}

#[cfg(feature = "m9")]
pub(super) fn validate_exti() -> core::result::Result<u32, super::exti_validation::Failure> {
    use super::exti_validation::Failure;

    const REQUESTS: &[Request] = &[
        Request::exclusive(Resource::ExtiLine(0)),
        Request::exclusive(Resource::ExtiLine(3)),
        Request::exclusive(Resource::ExtiLine(4)),
        Request::exclusive(Resource::ExtiLine(5)),
        Request::exclusive(Resource::ExtiLine(6)),
        Request::exclusive(Resource::ExtiLine(10)),
        Request::exclusive(Resource::ExtiLine(11)),
        Request::exclusive(Resource::Interrupt(22)),
        Request::exclusive(Resource::Interrupt(25)),
        Request::exclusive(Resource::Interrupt(26)),
        Request::exclusive(Resource::Interrupt(39)),
        Request::exclusive(Resource::Interrupt(56)),
    ];
    let id = MODEL
        .0
        .with(|table| table.register(mock_info("exti-test"), mock(), REQUESTS))
        .and_then(core::convert::identity)
        .map_err(|error| Failure::Device("register", error))?;
    let result = MODEL
        .init(id)
        .map_err(|error| Failure::Device("init", error))
        .and_then(|()| {
            let result = super::exti_validation::validate();
            MODEL
                .deinit(id)
                .map_err(|error| Failure::Device("deinit", error))?;
            result
        });
    unregister(id).map_err(|error| Failure::Device("unregister", error))?;
    result
}
