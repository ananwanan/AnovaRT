// SPDX-License-Identifier: Apache-2.0
//! Board acceptance workload for IPC and software timers.

#[path = "../m5/metrics.rs"]
pub(crate) mod metrics;
#[path = "../m5/runtime.rs"]
pub(crate) mod runtime;

#[cfg(feature = "m9-buzzer-diagnostic")]
mod buzzer_validation;
#[cfg(feature = "m8")]
mod device_validation;
#[cfg(feature = "m11")]
mod display_validation;
#[cfg(feature = "m10-dma-irq")]
mod dma_validation;
#[cfg(feature = "m9")]
mod exti_validation;
#[cfg(feature = "m11-lcd-probe")]
mod lcd_probe;
#[cfg(feature = "m9-output-bench")]
mod output_validation;
#[cfg(feature = "m10-shared-bus")]
pub(crate) mod shared_bus;
#[cfg(feature = "m11-touch-probe")]
mod touch_probe;

use anova_board::{Led, irq, memory, usart::Usart1};
use anova_cortex_m::{context, cycles::CycleCounter, interrupt, nvic::Priority, systick};
use anova_kernel::{
    memory::pool::MemoryPool,
    task::{State, TaskId, stack::StackStorage},
};
use core::{
    fmt::Write,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use runtime::{
    m7::{self, Error, Message, Mode, Queue, Timeout, TimerId},
    sync::{EventFlags, Mutex, Semaphore},
};

const IRQ: irq::Irq = irq::DMA1_CHANNEL2;
const MESSAGES: u32 = 500_000;
const END: Message = [0xff; 32];
static MIX_MUTEX: Mutex<u32> = Mutex::new(0);
static RECEIVED: AtomicU32 = AtomicU32::new(0);
static CALLBACKS: AtomicU32 = AtomicU32::new(0);
static LAST_CALLBACK: AtomicU32 = AtomicU32::new(0);
static CONTROLLER_PEAK: AtomicU32 = AtomicU32::new(0);
static mut CONTROLLER_ID: Option<TaskId> = None;
static WORKER_PEAK: AtomicU32 = AtomicU32::new(0);
static EPOCH: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static BITS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
const CONTROLLER_WORDS: usize = if cfg!(any(
    feature = "m10-dma-irq",
    feature = "m10-shared-bus",
    feature = "m11"
)) {
    1024
} else {
    768
};
#[unsafe(export_name = "M7_CONTROLLER_STACK")]
static mut CONTROLLER: StackStorage<CONTROLLER_WORDS> = StackStorage([0; CONTROLLER_WORDS]);
#[unsafe(export_name = "M7_IDLE_STACK")]
static mut IDLE: StackStorage<128> = StackStorage([0; 128]);
#[unsafe(export_name = "M7_SERVICE_STACK")]
static mut SERVICE: StackStorage<256> = StackStorage([0; 256]);
#[unsafe(export_name = "M7_WORKERS_STACK")]
static mut WORKERS: [StackStorage<256>; 4] = [const { StackStorage([0; 256]) }; 4];

#[derive(Clone, Copy)]
struct Signals {
    queue: Queue,
    stress: Queue,
    ack: [Semaphore; 2],
    event: EventFlags,
    #[cfg(feature = "m10-shared-bus")]
    bus_event: EventFlags,
}

struct Setup {
    led: Led,
    uart: Option<Usart1>,
    clocks: anova_board::rcc::Clocks,
    pool: MemoryPool<'static>,
}

static mut SIGNALS: Option<Signals> = None;
static mut SETUP: Option<Setup> = None;

fn signals() -> Signals {
    // SAFETY: Boot publishes once before starting the scheduler or IRQ.
    unsafe { (&raw const SIGNALS).read().unwrap() }
}

pub fn run(
    led: Led,
    mut uart: Option<Usart1>,
    clocks: anova_board::rcc::Clocks,
    pool: MemoryPool<'static>,
) -> ! {
    let hclk = clocks.hclk_hz;
    report(&mut uart, "START");
    let counter = CycleCounter::probe();
    if let Some(counter) = &counter {
        metrics::enable(counter);
        metrics::record(metrics::Kind::CounterRead, metrics::stamp());
    }
    report(
        &mut uart,
        format_args!(
            "CLOCK {hclk} Hz HEAP={} DWT={} WRAP={}",
            if cfg!(feature = "heap-tlsf") {
                "TLSF"
            } else {
                "none"
            },
            counter.is_some(),
            cfg!(feature = "m7-test-wrap")
        ),
    );
    let signals = Signals {
        queue: Queue::new(1).unwrap(),
        stress: Queue::new(16).unwrap(),
        ack: [Semaphore::new(0, 1).unwrap(), Semaphore::new(0, 1).unwrap()],
        event: EventFlags::new().unwrap(),
        #[cfg(feature = "m10-shared-bus")]
        bus_event: EventFlags::new().unwrap(),
    };
    // SAFETY: Boot publishes state once and lends disjoint static stacks.
    unsafe {
        (&raw mut SIGNALS).write(Some(signals));
        (&raw mut SETUP).write(Some(Setup {
            led,
            uart,
            clocks,
            pool,
        }));
        let service = &raw mut SERVICE;
        m7::install_service(&mut (*service).0).unwrap();
        let controller_stack = &raw mut CONTROLLER;
        let id = runtime::create_static(
            "M7 controller",
            2,
            &mut (*controller_stack).0,
            controller,
            0,
        )
        .unwrap();
        (&raw mut CONTROLLER_ID).write(Some(id));
    }
    IRQ.clear_pending();
    IRQ.set_priority(Priority::new(3).unwrap());
    IRQ.enable();
    // SAFETY: The single boot path lends Idle's dedicated stack once.
    let idle = &raw mut IDLE;
    runtime::start(unsafe { &mut (*idle).0 }).unwrap();
    anova_cortex_m::halt()
}

#[unsafe(no_mangle)]
extern "C" fn m4_irq() {
    assert!(IRQ.is_active());
    let queue = signals().queue;
    assert_eq!(queue.receive(Timeout::NoWait), Err(Error::InvalidContext));
    assert_eq!(
        queue.send([0; 32], Timeout::Forever),
        Err(Error::InvalidContext)
    );
    let start = metrics::stamp();
    queue.try_send_from_isr([7; 32]).unwrap();
    metrics::record(metrics::Kind::Irq, start);
    queue.try_send_from_isr([8; 32]).unwrap();
    assert_eq!(queue.try_send_from_isr([9; 32]), Err(Error::Full));
    signals().ack[0].give_from_isr().unwrap();
    signals().event.set_from_isr(2).unwrap();
}

fn report(uart: &mut Option<Usart1>, value: impl core::fmt::Display) {
    if let Some(uart) = uart {
        let _ = writeln!(uart, "[M7] {value}\r");
    }
}

fn stage(uart: &mut Option<Usart1>, number: u32, name: &str) {
    M7_STATUS.store(number, Relaxed);
    report(uart, format_args!("stage={number} {name}"));
}

fn spawn(index: usize, priority: u8, entry: context::Entry, arg: u32) -> TaskId {
    assert!(index < 4);
    // SAFETY: The controller only uses a disjoint stack or one already reaped.
    let storage = unsafe { &mut (*(&raw mut WORKERS).cast::<StackStorage<256>>().add(index)).0 };
    runtime::create_static("M7 worker", priority, storage, entry, arg).unwrap()
}

fn reclaim(task: TaskId) {
    let began = crate::m2::ticks();
    while runtime::state(task).unwrap() != State::Terminated {
        assert!(
            crate::m2::ticks().wrapping_sub(began) < 100,
            "worker {task:?} did not exit"
        );
        runtime::sleep_ticks(1).unwrap();
    }
    let usage = runtime::usage(task).unwrap();
    assert!(usage.canary_intact && usage.pointer_valid);
    WORKER_PEAK.fetch_max(usage.peak_used as u32, Relaxed);
    let _ = runtime::reap(task).unwrap();
}

extern "C" fn send_blocked(_: u32) {
    signals().queue.send([3; 32], Timeout::Forever).unwrap();
}

extern "C" fn receive_cancelled(_: u32) {
    assert_eq!(
        signals().queue.receive(Timeout::Forever),
        Err(Error::Cancelled)
    );
}

extern "C" fn trigger_irq(_: u32) {
    metrics::pendsv_sample();
    IRQ.set_pending();
}

extern "C" fn probe_controller(_: u32) {
    // SAFETY: Boot published the controller ID before any task could run.
    let id = unsafe { (&raw const CONTROLLER_ID).read().unwrap() };
    let stack = runtime::usage(id).unwrap();
    assert!(stack.canary_intact && stack.pointer_valid);
    CONTROLLER_PEAK.store(stack.peak_used as u32, Relaxed);
}

fn message(producer: u32, sequence: u32) -> Message {
    let mut message = [0; 32];
    message[..4].copy_from_slice(&producer.to_le_bytes());
    message[4..8].copy_from_slice(&sequence.to_le_bytes());
    for (index, byte) in message[8..].iter_mut().enumerate() {
        *byte = sequence
            .rotate_left(index as u32)
            .wrapping_add(0x9e37_79b9 ^ producer) as u8;
    }
    message
}

extern "C" fn produce(producer: u32) {
    let signals = signals();
    for sequence in 0..MESSAGES {
        signals
            .stress
            .send(message(producer, sequence), Timeout::Forever)
            .unwrap();
        if sequence % 32 == 31 {
            signals.ack[producer as usize]
                .take(Timeout::Forever)
                .unwrap();
            if sequence < 16 * 32 {
                metrics::pendsv_sample();
            }
        }
    }
}

extern "C" fn consume(_: u32) {
    let signals = signals();
    loop {
        let actual = signals.stress.receive(Timeout::Forever).unwrap();
        if actual == END {
            return;
        }
        let producer = u32::from_le_bytes(actual[..4].try_into().unwrap());
        let sequence = u32::from_le_bytes(actual[4..8].try_into().unwrap());
        assert!(
            producer < 2 && sequence < MESSAGES,
            "producer={producer} seq={sequence}"
        );
        assert_eq!(
            actual,
            message(producer, sequence),
            "producer={producer} seq={sequence}"
        );
        let producer = producer as usize;
        // The per-producer 32-message windows permit two consumers to verify
        // out of order, while detecting every duplicate, gap or corruption.
        let release = interrupt::critical_section(|| {
            assert_eq!(sequence / 32, EPOCH[producer].load(Relaxed));
            let bit = 1 << (sequence % 32);
            let previous = BITS[producer].fetch_or(bit, Relaxed);
            assert_eq!(previous & bit, 0, "duplicate seq={sequence}");
            if previous | bit == u32::MAX {
                BITS[producer].store(0, Relaxed);
                EPOCH[producer].fetch_add(1, Relaxed);
                true
            } else {
                false
            }
        });
        RECEIVED.fetch_add(1, Relaxed);
        if release {
            signals.ack[producer].give().unwrap();
        }
    }
}

fn normal_callback(_: TimerId) {
    assert!(!interrupt::in_interrupt_context() && interrupt::interrupts_enabled());
    assert!(context::uses_process_stack());
    LAST_CALLBACK.store(crate::m2::ticks(), Relaxed);
    CALLBACKS.fetch_add(1, Relaxed);
    signals().event.set(1).unwrap();
}

fn check_callback(id: TimerId) {
    assert_eq!(runtime::sleep_ticks(1), Err(runtime::Error::Caller));
    assert_eq!(
        signals().queue.receive(Timeout::Forever),
        Err(Error::InvalidContext)
    );
    assert_eq!(
        MIX_MUTEX.lock().err(),
        Some(runtime::sync::Error::InvalidContext)
    );
    drop(MIX_MUTEX.try_lock().unwrap());
    assert_eq!(
        m7::destroy_timer(id),
        Err(anova_kernel::task::scheduler::timer::Error::Busy)
    );
    m7::stop_timer(id).unwrap();
    normal_callback(id);
}

extern "C" fn controller(_: u32) {
    // SAFETY: The controller runs once and is the only reader of the setup loan.
    let Setup {
        led,
        mut uart,
        clocks,
        pool,
    } = unsafe { (&raw mut SETUP).replace(None).unwrap() };
    let hclk = clocks.hclk_hz;
    let [
        _,
        _,
        scheduler,
        wait,
        _,
        _,
        ipc_bytes,
        timer_bytes,
        stack_bytes,
    ] = core::hint::black_box(M7_LAYOUT);
    report(
        &mut uart,
        format_args!(
            "RESOURCE scheduler={scheduler} wait/task={wait} ipc={ipc_bytes} timer={timer_bytes} timer-PSP={stack_bytes}"
        ),
    );
    assert_eq!(
        hclk,
        if cfg!(feature = "confirmed-hse-8mhz") {
            72_000_000
        } else {
            8_000_000
        }
    );
    systick::start(hclk, anova_kernel::time::TICK_HZ).unwrap();
    #[cfg(feature = "m11-lcd-probe")]
    lcd_probe::report(&mut uart);
    #[cfg(feature = "m11-lcd-demo")]
    lcd_probe::demo::report(&mut uart);
    #[cfg(feature = "m11-touch-probe")]
    touch_probe::report(&mut uart, hclk);
    #[cfg(feature = "m10-dma-irq")]
    dma_validation::run(&mut uart, signals().event);
    #[cfg(feature = "m10-shared-bus")]
    shared_bus::validation::run(&mut uart, clocks);
    #[cfg(feature = "m11")]
    let led = display_validation::run(led, &mut uart, hclk);
    let Signals {
        queue,
        stress,
        event,
        ..
    } = signals();

    stage(&mut uart, 1, "TIMER WRAP/ONESHOT");
    let single = m7::create_timer(4, Mode::OneShot, normal_callback).unwrap();
    let start = interrupt::critical_section(|| {
        #[cfg(feature = "m7-test-wrap")]
        crate::m2::seed_wrap();
        let start = crate::m2::ticks();
        m7::start_timer(single).unwrap();
        start
    });
    event.wait_all(1, true, Timeout::Ticks(100)).unwrap();
    let callback = LAST_CALLBACK.load(Relaxed);
    assert!(callback.wrapping_sub(start) >= 4);
    if cfg!(feature = "m7-test-wrap") {
        assert!(callback < start, "start={start} callback={callback}");
    }
    report(
        &mut uart,
        format_args!("TIMER ONESHOT start={start:#010x} callback={callback:#010x}"),
    );
    assert_eq!(CALLBACKS.load(Relaxed), 1);
    assert!(!m7::timer_active(single).unwrap());
    m7::destroy_timer(single).unwrap();

    stage(&mut uart, 2, "QUEUE BASIC/FULL/BLOCK");
    assert_eq!(queue.try_send_from_isr([0; 32]), Err(Error::InvalidContext));
    assert_eq!(queue.try_receive(), Err(Error::Empty));
    queue.try_send([1; 32]).unwrap();
    assert!(queue.status().unwrap().is_full());
    assert_eq!(queue.try_send([2; 32]), Err(Error::Full));
    let sender = spawn(0, 1, send_blocked, 0);
    assert_eq!(runtime::state(sender), Ok(State::Blocked));
    assert_eq!(runtime::task_priority(sender), Ok(1));
    assert!(runtime::wake(sender).is_err());
    assert!(runtime::sync::cancel(sender).is_err());
    assert_eq!(queue.try_receive(), Ok([1; 32]));
    assert_eq!(queue.try_send([4; 32]), Err(Error::Full));
    assert_eq!(queue.try_receive(), Ok([3; 32]));
    reclaim(sender);

    stage(&mut uart, 3, "QUEUE TIMEOUT/CANCEL");
    runtime::watch(runtime::current_task().unwrap().unwrap());
    assert_eq!(queue.receive(Timeout::Ticks(2)), Err(Error::Timeout));
    runtime::record_arrival();
    let cancelled = spawn(0, 1, receive_cancelled, 0);
    assert_ne!(sender, cancelled);
    assert_eq!(m7::cancel(sender), Err(Error::InvalidTask));
    m7::cancel(cancelled).unwrap();
    assert_eq!(m7::cancel(cancelled), Err(Error::InvalidTask));
    reclaim(cancelled);

    stage(&mut uart, 4, "QUEUE IRQ DIRECT HANDOFF");
    let notifier = spawn(0, 3, trigger_irq, 0);
    runtime::watch(runtime::current_task().unwrap().unwrap());
    assert_eq!(queue.receive(Timeout::Ticks(100)), Ok([7; 32]));
    runtime::record_arrival();
    runtime::sleep_ticks(1).unwrap();
    reclaim(notifier);
    assert_eq!(queue.try_receive(), Ok([8; 32]));
    assert_eq!(queue.try_receive(), Err(Error::Empty));
    assert_eq!(signals().ack[0].take(Timeout::NoWait), Ok(()));
    assert_eq!(event.get().unwrap() & 2, 2);
    event.clear(2).unwrap();
    assert_eq!(
        event.wait_any(2, true, Timeout::NoWait),
        Err(runtime::sync::Error::WouldBlock)
    );

    stage(&mut uart, 5, "TIMER SIMULTANEOUS/RESTART/CANCEL");
    let baseline = CALLBACKS.load(Relaxed);
    let ids: [TimerId; 16] =
        core::array::from_fn(|_| m7::create_timer(2, Mode::OneShot, normal_callback).unwrap());
    interrupt::critical_section(|| {
        for id in ids {
            m7::start_timer(id).unwrap();
        }
    });
    runtime::sleep_ticks(32).unwrap();
    assert_eq!(CALLBACKS.load(Relaxed) - baseline, 16);
    for id in ids {
        m7::destroy_timer(id).unwrap();
    }
    let stopped = m7::create_timer(1, Mode::OneShot, normal_callback).unwrap();
    interrupt::critical_section(|| {
        m7::start_timer(stopped).unwrap();
        m7::stop_timer(stopped).unwrap();
    });
    runtime::sleep_ticks(3).unwrap();
    assert_eq!(CALLBACKS.load(Relaxed) - baseline, 16);
    m7::destroy_timer(stopped).unwrap();
    let periodic = m7::create_timer(2, Mode::Periodic, check_callback).unwrap();
    assert_ne!(periodic, ids[0]);
    m7::set_period(periodic, 3).unwrap();
    m7::restart_timer(periodic).unwrap();
    runtime::sleep_ticks(8).unwrap();
    assert_eq!(CALLBACKS.load(Relaxed) - baseline, 17);
    assert!(!m7::timer_active(periodic).unwrap());
    m7::destroy_timer(periodic).unwrap();

    #[cfg(feature = "m9")]
    let exti_result = device_validation::validate_exti();
    #[cfg(feature = "m9")]
    if let Some(console) = uart.as_mut() {
        use core::fmt::Write;
        match &exti_result {
            Ok(drops) => {
                let _ = writeln!(
                    console,
                    "[M9][EXTI] PASS SOFTWARE_ONLY EXPECTED_DROPS={drops} DEBOUNCE=PASS_SYNTHETIC_LEVELS\r"
                );
            }
            Err(error) => {
                let _ = writeln!(console, "[M9][EXTI] FAIL {error}\r");
            }
        }
    }
    #[cfg(feature = "m9-acceptance")]
    assert!(exti_result.is_ok(), "EXTI acceptance failed");
    if cfg!(feature = "m9-button-probe") {
        #[cfg(feature = "m9-button-probe")]
        run_button_probe(led, uart);
    }
    if cfg!(feature = "m9-adc-probe") {
        #[cfg(feature = "m9-adc-probe")]
        device_validation::run_adc_probe(uart, clocks);
    }
    #[cfg(feature = "m9-tim-probe")]
    validate_tim4(&mut uart, clocks);
    #[cfg(feature = "m9-output-bench")]
    output_validation::validate(&led, &mut uart, clocks);
    if cfg!(feature = "m9-buzzer-diagnostic") {
        #[cfg(feature = "m9-buzzer-diagnostic")]
        buzzer_validation::run(led, uart, clocks);
    }
    #[cfg(feature = "confirmed-m9-pwm-pb6")]
    validate_pwm_pin(&mut uart, clocks);
    #[cfg(any(
        feature = "confirmed-m9-beep-active-high",
        feature = "confirmed-m9-beep-active-low"
    ))]
    validate_active_buzzer(&mut uart);
    if cfg!(all(
        feature = "m9-output-bench",
        not(feature = "m9-acceptance")
    )) {
        #[cfg(all(feature = "m9-output-bench", not(feature = "m9-acceptance")))]
        output_validation::finish(led, uart);
    }
    stage(&mut uart, 6, "QUEUE STRESS START");
    let periodic = m7::create_timer(2, Mode::Periodic, normal_callback).unwrap();
    let churn = m7::create_timer(1, Mode::OneShot, normal_callback).unwrap();
    m7::start_timer(periodic).unwrap();
    let consumers = [spawn(0, 3, consume, 0), spawn(1, 3, consume, 0)];
    let producers = [spawn(2, 3, produce, 0), spawn(3, 3, produce, 1)];
    let mut next_log = 100_000;
    let mut timer_rounds = 0;
    let mut last_progress_at = crate::m2::ticks();
    let mut last_log_at = last_progress_at;
    #[cfg(feature = "m9-acceptance")]
    let stress_started = last_progress_at;
    let mut last_received = RECEIVED.load(Relaxed);
    let stress_baseline = CALLBACKS.load(Relaxed);
    let mut max_wait_ticks = 0;
    #[cfg(feature = "m9-acceptance")]
    let mut adc = device_validation::AdcStress::start(clocks).unwrap();
    #[cfg(feature = "m9-acceptance")]
    let minimum_timer_rounds = 625;
    #[cfg(not(feature = "m9-acceptance"))]
    let minimum_timer_rounds = 128;
    while producers
        .iter()
        .any(|&task| runtime::state(task) != Ok(State::Terminated))
        || timer_rounds < minimum_timer_rounds
    {
        let received = RECEIVED.load(Relaxed);
        let now = crate::m2::ticks();
        #[cfg(feature = "m9-acceptance")]
        assert!(
            now.wrapping_sub(stress_started) < 2_700_000,
            "M9 stress deadline"
        );
        if received != last_received {
            last_received = received;
            last_progress_at = now;
        }
        assert!(
            received == 1_000_000 || now.wrapping_sub(last_progress_at) < 10_000,
            "stalled at {received} messages"
        );
        if received >= next_log || now.wrapping_sub(last_log_at) >= 10_000 {
            report(&mut uart, format_args!("QUEUE STRESS received={received}"));
            next_log = (received / 100_000 + 1) * 100_000;
            last_log_at = now;
        }
        assert!(runtime::consistent());
        m7::restart_timer(churn).unwrap();
        #[cfg(feature = "m9-acceptance")]
        adc.sample_batch();
        let began = crate::m2::ticks();
        assert!(event.wait_all(1, true, Timeout::Ticks(100)).is_ok());
        max_wait_ticks = max_wait_ticks.max(crate::m2::ticks().wrapping_sub(began));
        *MIX_MUTEX.lock().unwrap() += 1;
        runtime::sleep_ticks(2).unwrap();
        m7::stop_timer(churn).unwrap();
        timer_rounds += 1;
    }
    #[cfg(feature = "m9-acceptance")]
    {
        let (conversions, error) = adc.finish().unwrap();
        report(
            &mut uart,
            format_args!("M9 ADC_STRESS conversions={conversions} error={error:?}"),
        );
        assert_eq!((conversions, error), (10_000, None));
    }
    assert!(CALLBACKS.load(Relaxed) - stress_baseline >= 128);
    m7::stop_timer(periodic).unwrap();
    m7::destroy_timer(periodic).unwrap();
    m7::destroy_timer(churn).unwrap();
    assert_eq!(RECEIVED.load(Relaxed), 1_000_000);
    for producer in producers {
        reclaim(producer);
    }
    for _ in consumers {
        stress.send(END, Timeout::Ticks(100)).unwrap();
    }
    runtime::sleep_ticks(2).unwrap();
    for consumer in consumers {
        reclaim(consumer);
    }
    assert!(stress.status().unwrap().is_empty());
    assert_eq!(pool.stats().used, 0);
    report(
        &mut uart,
        format_args!(
            "QUEUE STRESS PASS count=1000000 timer-rounds={timer_rounds} max-event-wait-ticks={max_wait_ticks}"
        ),
    );

    stage(&mut uart, 7, "TIMER SERVICE/IDLE/STACK");
    metrics::freeze_and_report(uart.as_mut());
    let probe = spawn(0, 3, probe_controller, 0);
    runtime::yield_now().unwrap();
    runtime::sleep_ticks(2).unwrap();
    reclaim(probe);
    let service_id = m7::service_task().unwrap();
    assert_eq!(runtime::state(service_id), Ok(State::Blocked));
    let service = runtime::usage(service_id).unwrap();
    let idle = runtime::idle_usage();
    let msp = crate::m3::measure_stack(&memory::regions());
    for stack in [service, idle, msp] {
        assert!(stack.canary_intact && stack.pointer_valid);
    }
    assert!(runtime::IDLE_ENTRIES.load(Relaxed) > 0);
    assert!(runtime::SWITCHES.load(Relaxed) > 0);
    #[cfg(feature = "m9-acceptance")]
    {
        let switches = runtime::SWITCHES.load(Relaxed);
        let idle_entries = runtime::IDLE_ENTRIES.load(Relaxed);
        report(
            &mut uart,
            format_args!(
                "M9 SWITCHES={switches} IDLE_ENTRIES={idle_entries} IPC_SENT=1000000 IPC_RECEIVED=1000000"
            ),
        );
    }
    assert_eq!(
        context::main_stack_pointer(),
        memory::regions().main_stack.end
    );
    #[cfg(feature = "heap-tlsf")]
    {
        let heap = crate::m3::heap_stats();
        assert_eq!(heap.allocated_blocks, 0);
        report(&mut uart, format_args!("TLSF {heap:?}"));
    }
    report(
        &mut uart,
        format_args!(
            "STACK controller-PSP={} worker-PSP={} service-PSP={} idle-PSP={} MSP={}",
            CONTROLLER_PEAK.load(Relaxed),
            WORKER_PEAK.load(Relaxed),
            service.peak_used,
            idle.peak_used,
            msp.peak_used
        ),
    );
    if !metrics::m7_complete() {
        report(
            &mut uart,
            "FAIL DWT unavailable or required samples missing",
        );
        M7_STATUS.store(0x4d37_4457, Relaxed);
        anova_cortex_m::halt();
    }
    report(&mut uart, "PASS");
    interrupt::dmb();
    M7_STATUS.store(0x4d37_5041, Relaxed);
    #[cfg(feature = "m8")]
    device_validation::run(led, uart, clocks);
    #[cfg(not(feature = "m8"))]
    let mut led = led;
    #[cfg(not(feature = "m8"))]
    loop {
        led.set(true);
        runtime::sleep_ticks(500).unwrap();
        led.set(false);
        runtime::sleep_ticks(500).unwrap();
    }
}

#[cfg(feature = "m9")]
static TIM4_UPDATES: AtomicU32 = AtomicU32::new(0);

#[cfg(feature = "m9")]
#[unsafe(no_mangle)]
extern "C" fn m9_tim4_irq() {
    // SAFETY: Only the clocked one-shot probe enables this IRQ.
    unsafe { anova_board::timer::Tim4::acknowledge_one_shot_irq() };
    TIM4_UPDATES.fetch_add(1, Relaxed);
}

#[cfg(feature = "m9-tim-probe")]
fn validate_tim4(uart: &mut Option<Usart1>, clocks: anova_board::rcc::Clocks) {
    use anova_board::timer::{Duty, Period, Tim4, timer_clock};
    use core::fmt::Write;

    let clock = timer_clock(clocks.hclk_hz, clocks.pclk1_hz).unwrap();
    let period = Period::for_hz(clock, 10).unwrap();
    let Duty::Compare(compare) = Duty::from_basis_points(period.reload, 5000).unwrap() else {
        unreachable!();
    };
    // SAFETY: The opt-in probe has sole ownership of TIM4 and its RCC bits.
    let mut timer = unsafe { Tim4::claim() };
    let irq = anova_board::irq::Irq::new(30).unwrap();
    TIM4_UPDATES.store(0, Relaxed);
    irq.clear_pending();
    irq.set_priority(anova_cortex_m::nvic::Priority::new(3).unwrap());
    irq.enable();
    timer.start_internal_pwm(period, compare);
    runtime::sleep_ticks(65).unwrap();
    let mid = timer.state();
    runtime::sleep_ticks(65).unwrap();
    let end = timer.state();
    irq.disable();
    irq.clear_pending();
    let updates = TIM4_UPDATES.load(Relaxed);
    let result = if mid == (true, true, false) && end == (false, true, true) && updates == 1 {
        "PASS"
    } else {
        "FAIL"
    };
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(
            console,
            "[M9][TIM4] {result} INTERNAL_PWM CLOCK={clock} PSC={} ARR={} CCR1={compare} MID={mid:?} END={end:?} UPDATE_IRQS={updates}\r",
            period.prescaler, period.reload
        );
    }
    #[cfg(feature = "m9-acceptance")]
    assert_eq!(
        (mid, end, updates),
        ((true, true, false), (false, true, true), 1)
    );
}

#[cfg(feature = "m9-button-probe")]
fn run_button_probe(mut led: Led, mut uart: Option<Usart1>) -> ! {
    use anova_board::exti::Line;
    use anova_cortex_m::nvic::Priority;
    use anova_device::button::Button;
    use core::fmt::Write;

    const LINES: [u8; 3] = [0, 4, 3];
    const NAMES: [&str; 3] = ["WKUP", "KEY0", "KEY1"];
    const ACTIVE_HIGH: [bool; 3] = [true, false, false];
    const DEBOUNCE: u32 = 20;
    // SAFETY: The software EXTI check released these pins' routes, and this
    // exclusive probe mode owns the three pins and dedicated vectors.
    let (inputs, mut routes) = unsafe { anova_board::ButtonInputs::init() };
    let initial = inputs.levels();
    let mut buttons: [Button; 3] = core::array::from_fn(|i| {
        Button::new(ACTIVE_HIGH[i], DEBOUNCE, initial[i], crate::m2::ticks()).unwrap()
    });
    interrupt::critical_section(|| {
        for (line, route) in LINES.into_iter().zip(&mut routes) {
            Line::new(line).unwrap().irq().clear_pending();
            // SAFETY: The M9 dispatcher is installed and these vectors are dedicated.
            unsafe { route.enable_vector(Priority::new(3).unwrap()) };
            route.mask(false);
        }
    });
    if let Some(console) = uart.as_mut() {
        let [wkup, key0, key1] = initial.map(u8::from);
        let _ = writeln!(
            console,
            "[M9][BUTTON][EXTI] READY WKUP={wkup} KEY0={key0} KEY1={key1}\r"
        );
    }
    let mut last_edge = [None; 3];
    loop {
        for on in [false, true] {
            led.set(on);
            for _ in 0..100 {
                runtime::sleep_ticks(5).unwrap();
                let (edges, levels, now) = interrupt::critical_section(|| {
                    (
                        exti_validation::BUTTON_EDGES.swap(0, Relaxed),
                        inputs.levels(),
                        crate::m2::ticks(),
                    )
                });
                for (i, button) in buttons.iter_mut().enumerate() {
                    let line = LINES[i];
                    let edge = edges & (1 << line) != 0;
                    if edge {
                        last_edge[i] = Some(now);
                    }
                    if let Some(since) = last_edge[i] {
                        button.observe(levels[i], now, edge);
                        if let Some(event) = button.take_event()
                            && let Some(console) = uart.as_mut()
                        {
                            let name = NAMES[i];
                            let _ = writeln!(
                                console,
                                "[M9][BUTTON][EXTI] {name} {event:?} LINE={line} TICK={now}\r"
                            );
                        }
                        if now.wrapping_sub(since) >= DEBOUNCE
                            && button.pressed() == (levels[i] == ACTIVE_HIGH[i])
                        {
                            last_edge[i] = None;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(feature = "confirmed-m9-pwm-pb6")]
fn validate_pwm_pin(uart: &mut Option<Usart1>, clocks: anova_board::rcc::Clocks) {
    use anova_board::{
        devices::Tim4Output,
        timer::{Duty, Period, Tim4, timer_clock},
    };

    let clock = timer_clock(clocks.hclk_hz, clocks.pclk1_hz).unwrap();
    let period = Period::for_hz(clock, 1_000).unwrap();
    // SAFETY: This probe owns TIM4 and the feature confirms PB6 is safe to drive.
    let (mut timer, pin) = unsafe {
        let mut timer = Tim4::claim();
        timer.start_pwm(period, Duty::Inactive, true);
        (timer, Tim4Output::init())
    };
    for duty in [0, 2_500, 5_000, 10_000] {
        let setting = Duty::from_basis_points(period.reload, duty).unwrap();
        // SAFETY: The probe still owns the confirmed GPIO and timer route.
        unsafe { timer.start_pwm(period, setting, true) };
        if let Some(console) = uart.as_mut() {
            let _ = writeln!(console, "[M9][PWM] PB6 HZ=1000 DUTY_BP={duty}\r");
        }
        runtime::sleep_ticks(2_000).unwrap();
    }
    timer.stop_pwm();
    pin.park_low();
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(console, "[M9][PWM] PB6 STOPPED MEASUREMENT_PENDING\r");
    }
}

#[cfg(all(
    feature = "confirmed-m9-beep-active-high",
    feature = "confirmed-m9-beep-active-low"
))]
compile_error!("Select only one confirmed PB8 buzzer polarity");

#[cfg(any(
    feature = "confirmed-m9-beep-active-high",
    feature = "confirmed-m9-beep-active-low"
))]
fn validate_active_buzzer(uart: &mut Option<Usart1>) {
    use anova_board::devices::ActiveBuzzer;
    use anova_device::buzzer::{Buzzer, Output};

    const HIGH: bool = cfg!(feature = "confirmed-m9-beep-active-high");
    const DURATION: u32 = 200;
    // SAFETY: The probe owns PB8 and the chosen feature confirms drive and idle.
    let mut pin = unsafe { ActiveBuzzer::init(!HIGH) };
    let mut buzzer = Buzzer::new(Output::Active(&mut pin), HIGH).unwrap();
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(console, "[M9][BUZZER] PB8 START TICKS={DURATION}\r");
    }
    buzzer
        .start_for(None, crate::m2::ticks(), DURATION)
        .unwrap();
    let slept = runtime::sleep_ticks(DURATION);
    buzzer.service(crate::m2::ticks()).unwrap();
    let stopped = slept.is_ok() && !buzzer.is_active();
    buzzer.stop().unwrap();
    #[cfg(feature = "m9-acceptance")]
    {
        drop(buzzer);
        assert!(stopped && !pin.high(), "PB8 did not stop inactive");
    }
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(
            console,
            "[M9][BUZZER] PB8 TIMER_STOP={stopped} AUDIBLE_CHECK_PENDING\r"
        );
    }
}

#[unsafe(no_mangle)]
static M7_STATUS: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
static M7_LAYOUT: [u32; 9] = [
    size_of::<TaskId>() as u32,
    runtime::TCB_BYTES as u32,
    runtime::SCHEDULER_BYTES as u32,
    runtime::SYNC_LAYOUT[0] as u32,
    runtime::SYNC_LAYOUT[1] as u32,
    runtime::SYNC_LAYOUT[2] as u32,
    runtime::m7::IPC_BYTES as u32,
    runtime::m7::TIMER_BYTES as u32,
    size_of::<StackStorage<256>>() as u32,
];
