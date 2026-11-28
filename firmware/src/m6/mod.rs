// SPDX-License-Identifier: Apache-2.0
//! Synchronization validation on the shared M5 Cortex-M3 runtime.

#[path = "../m5/metrics.rs"]
pub(crate) mod metrics;
#[path = "../m5/runtime.rs"]
pub(crate) mod runtime;

use anova_board::{Led, irq, memory, usart::Usart1};
use anova_cortex_m::{
    context,
    cycles::CycleCounter,
    interrupt,
    nvic::{Priority, SystemException},
    systick,
};
use anova_kernel::{
    memory::pool::MemoryPool,
    task::{State, TaskId, stack::StackStorage},
    time::TICK_HZ,
};
use core::{
    fmt::Write,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};
use runtime::sync::{Error, EventFlags, Mutex, Semaphore, Timeout};

const IRQ: irq::Irq = irq::DMA1_CHANNEL2;
const PAIRS: u32 = 500_000;
static A: Mutex<u32> = Mutex::new(0);
static B: Mutex<()> = Mutex::new(());
static EXTRA: Mutex<()> = Mutex::new(());
static STAGE: AtomicU32 = AtomicU32::new(0);
static COMPLETIONS: AtomicU32 = AtomicU32::new(0);
static DONATIONS: AtomicU32 = AtomicU32::new(0);
static IRQ_COUNT: AtomicU32 = AtomicU32::new(0);
static IRQ_AT: AtomicU32 = AtomicU32::new(0);
static CONTROLLER_PEAK: AtomicU32 = AtomicU32::new(0);
static WORKER_PEAK: AtomicU32 = AtomicU32::new(0);
static mut CONTROLLER: StackStorage<768> = StackStorage([0; 768]);
static mut IDLE: StackStorage<128> = StackStorage([0; 128]);
static mut WORKERS: [StackStorage<256>; 3] = [const { StackStorage([0; 256]) }; 3];

struct Setup {
    led: Led,
    uart: Option<Usart1>,
    hclk: u32,
    pool: MemoryPool<'static>,
}

#[derive(Clone, Copy)]
struct Signals {
    request: Semaphore,
    reply: Semaphore,
    ready: Semaphore,
    event: EventFlags,
}

static mut SETUP: Option<Setup> = None;
static mut SIGNALS: Option<Signals> = None;
static mut CONTROLLER_ID: Option<TaskId> = None;

fn signals() -> Signals {
    // SAFETY: Boot publishes once before any task or IRQ can run.
    unsafe { (&raw const SIGNALS).read().unwrap() }
}

pub fn run(led: Led, uart: Option<Usart1>, hclk: u32, pool: MemoryPool<'static>) -> ! {
    if let Some(counter) = CycleCounter::probe() {
        metrics::enable(&counter);
    }
    let signals = Signals {
        request: Semaphore::new(0, 1).unwrap(),
        reply: Semaphore::new(0, 1).unwrap(),
        ready: Semaphore::new(0, 1).unwrap(),
        event: EventFlags::new().unwrap(),
    };
    // SAFETY: One-shot boot publishes static state and disjoint stack loans
    // before SVC or enabling the validation IRQ.
    unsafe {
        (&raw mut SIGNALS).write(Some(signals));
        (&raw mut SETUP).write(Some(Setup {
            led,
            uart,
            hclk,
            pool,
        }));
        let storage = &raw mut CONTROLLER;
        let controller_id =
            runtime::create_static("M6 controller", 2, &mut (*storage).0, controller, 0).unwrap();
        (&raw mut CONTROLLER_ID).write(Some(controller_id));
    }
    IRQ.clear_pending();
    IRQ.set_priority(Priority::new(3).unwrap());
    IRQ.enable();
    // SAFETY: The single boot path lends the Idle stack exactly once.
    let storage = &raw mut IDLE;
    runtime::start(unsafe { &mut (*storage).0 }).unwrap();
    anova_cortex_m::halt()
}

#[unsafe(no_mangle)]
extern "C" fn m4_irq() {
    assert!(IRQ.is_active());
    assert!(
        memory::regions()
            .main_stack
            .contains(&context::main_stack_pointer())
    );
    let Signals { ready, event, .. } = signals();
    assert_eq!(A.try_lock().err(), Some(Error::InvalidContext));
    assert_eq!(ready.take(Timeout::NoWait), Err(Error::InvalidContext));
    assert_eq!(event.set(1), Err(Error::InvalidContext));
    IRQ_COUNT.fetch_add(1, Relaxed);
    let start = metrics::stamp();
    if let Some(start) = start {
        IRQ_AT.store(start, Relaxed);
    }
    match STAGE.load(Relaxed) {
        8 => ready.give_from_isr().unwrap(),
        12 | 131 | 132 => event.set_from_isr(0x10).unwrap(),
        _ => panic!("unexpected M6 IRQ"),
    }
    metrics::record(metrics::Kind::Irq, start);
}

extern "C" fn dispatch_irq(_: u32) {
    IRQ.set_pending();
    interrupt::synchronize();
}

extern "C" fn dispatch_race(_: u32) {
    interrupt::critical_section(|| {
        IRQ.set_pending();
        systick::pend();
    });
}

extern "C" fn cancelled_waiter(_: u32) {
    let Signals { ready, event, .. } = signals();
    ready.give().unwrap();
    assert_eq!(
        event.wait_all(0x100, false, Timeout::Forever),
        Err(Error::Cancelled)
    );
}

extern "C" fn stack_probe(_: u32) {
    // SAFETY: Boot publishes the immutable ID before any task runs.
    let controller = unsafe { (&raw const CONTROLLER_ID).read().unwrap() };
    let peak = runtime::usage(controller).unwrap();
    assert!(peak.canary_intact && peak.pointer_valid);
    CONTROLLER_PEAK.store(peak.peak_used as u32, Relaxed);
}

extern "C" fn root_owner(_: u32) {
    let b = B.lock().unwrap();
    let extra = EXTRA.lock().unwrap();
    signals().ready.give().unwrap();
    let id = runtime::current_task().unwrap().unwrap();
    assert_eq!(runtime::task_priority(id), Ok(2));
    DONATIONS.fetch_add(1, Relaxed);
    drop(extra);
    assert_eq!(runtime::task_priority(id), Ok(2));
    drop(b);
    assert_eq!(runtime::task_priority(id), Ok(20));
}

extern "C" fn intermediate_owner(_: u32) {
    let mut a = A.lock().unwrap();
    signals().ready.give().unwrap();
    let id = runtime::current_task().unwrap().unwrap();
    assert_eq!(runtime::task_priority(id), Ok(2));
    let b = B.lock().unwrap();
    assert_eq!(runtime::task_priority(id), Ok(2));
    *a += 1;
    drop(b);
    drop(a);
    assert_eq!(runtime::task_priority(id), Ok(6));
}

extern "C" fn medium(_: u32) {
    assert_eq!(
        DONATIONS.load(Relaxed),
        1,
        "M6 D: medium ran before boosted owner"
    );
}

extern "C" fn timed_owner(_: u32) {
    let _guard = A.lock().unwrap();
    let Signals { ready, reply, .. } = signals();
    ready.give().unwrap();
    reply.take(Timeout::Forever).unwrap();
}

extern "C" fn event_waiter(argument: u32) {
    let Signals { ready, event, .. } = signals();
    ready.give().unwrap();
    assert_eq!(event.wait_any(4, true, Timeout::Forever), Ok(4));
    COMPLETIONS.fetch_or(1 << argument, Relaxed);
}

fn wait_for_receiver(receiver: TaskId) {
    for _ in 0..3 {
        if runtime::state(receiver) == Ok(State::Blocked) {
            return;
        }
        runtime::yield_now().unwrap();
    }
    panic!("M6 P: receiver did not register its wait");
}

extern "C" fn stress_peer(_: u32) {
    // SAFETY: Boot publishes the immutable ID before any task runs.
    let controller = unsafe { (&raw const CONTROLLER_ID).read().unwrap() };
    let Signals { request, reply, .. } = signals();
    for iteration in 0..PAIRS {
        request.take(Timeout::Forever).unwrap();
        COMPLETIONS.fetch_add(1, Relaxed);
        *A.lock().unwrap() += 1;
        wait_for_receiver(controller);
        reply.give().unwrap();
        if iteration % 1024 == 0 {
            assert!(runtime::consistent());
            metrics::pendsv_sample();
        }
    }
}

fn spawn(
    slot: usize,
    name: &'static str,
    priority: u8,
    entry: context::Entry,
    argument: u32,
) -> TaskId {
    assert!(slot < 3);
    // SAFETY: The controller uses a slot only once before reclaiming it.
    // Reused stacks are obtained from reap, never by calling spawn twice.
    let storage = (&raw mut WORKERS).cast::<StackStorage<256>>();
    let stack = unsafe { &mut (*storage.add(slot)).0 };
    runtime::create_static(name, priority, stack, entry, argument).unwrap()
}

fn reclaim(uart: &mut Option<Usart1>, id: TaskId) -> &'static mut [u32] {
    for _ in 0..25 {
        if runtime::state(id) == Ok(State::Terminated) {
            let peak = runtime::usage(id).unwrap();
            assert!(peak.canary_intact && peak.pointer_valid);
            WORKER_PEAK.fetch_max(peak.peak_used as u32, Relaxed);
            if let Some(out) = uart.as_mut() {
                let _ = writeln!(out, "[M6] PSP task={id:?} peak={}\r", peak.peak_used);
            }
            return runtime::reap(id).unwrap();
        }
        runtime::sleep_ticks(1).unwrap();
    }
    panic!("M6 worker did not exit")
}

fn reuse(
    stack: &'static mut [u32],
    name: &'static str,
    priority: u8,
    entry: context::Entry,
    argument: u32,
) -> TaskId {
    runtime::create_static(name, priority, stack, entry, argument).unwrap()
}

fn record_irq_arrival() {
    let start = metrics::stamp().map(|_| IRQ_AT.load(Relaxed));
    metrics::record(metrics::Kind::Ready, start);
}

fn stage(uart: &mut Option<Usart1>, number: u32) {
    STAGE.store(number, Relaxed);
    M6_STATUS.store(number, Relaxed);
    if let Some(out) = uart.as_mut() {
        let _ = writeln!(out, "[M6] stage={number}\r");
    }
    assert!(runtime::consistent());
}

extern "C" fn controller(_: u32) {
    // SAFETY: One controller consumes the boot setup once, after SVC.
    let Setup {
        mut led,
        mut uart,
        hclk,
        mut pool,
    } = unsafe { (&raw mut SETUP).replace(None).unwrap() };
    // SAFETY: This immutable linked record is read once for ELF/debug evidence.
    let layout = unsafe { (&raw const M6_LAYOUT).read_volatile() };
    let Signals {
        request,
        reply,
        ready,
        event,
    } = signals();
    if let Some(out) = uart.as_mut() {
        let _ = writeln!(
            out,
            "[M6] HCLK={hclk} TLSF={} DWT={} TCB={} scheduler={} task-id={} wrap={}\r",
            cfg!(feature = "heap-tlsf"),
            metrics::stamp().is_some(),
            runtime::TCB_BYTES,
            runtime::SCHEDULER_BYTES,
            size_of::<TaskId>(),
            cfg!(feature = "m6-test-wrap")
        );
    }
    if let Some(out) = uart.as_mut() {
        let _ = writeln!(out, "[M6] layout={layout:?}\r");
    }
    let expected_hclk = if cfg!(feature = "confirmed-hse-8mhz") {
        72_000_000
    } else {
        8_000_000
    };
    assert_eq!(hclk, expected_hclk);
    assert!(metrics::stamp().is_some(), "M6 requires DWT CYCCNT");
    interrupt::critical_section(|| {
        for _ in 0..64 {
            let start = metrics::stamp();
            metrics::record(metrics::Kind::CounterRead, start);
        }
    });
    stage(&mut uart, 14);
    runtime::watch(runtime::current_task().unwrap().unwrap());
    let before = crate::m2::ticks();
    systick::start(hclk, TICK_HZ).unwrap();
    assert_eq!(ready.take(Timeout::Ticks(3)), Err(Error::Timeout));
    runtime::record_arrival();
    assert!(crate::m2::ticks().wrapping_sub(before) >= 3);
    if cfg!(feature = "m6-test-wrap") {
        assert!(crate::m2::ticks() < before);
    }

    stage(&mut uart, 1);
    for _ in 0..64 {
        let mut guard = A.try_lock().unwrap();
        assert_eq!(A.try_lock().err(), Some(Error::Deadlock));
        assert_eq!(runtime::sync::check_exit(), Err(Error::OwnerExited));
        *guard += 1;
    }
    assert_eq!(*A.try_lock().unwrap(), 64);
    interrupt::critical_section(|| {
        assert_eq!(ready.take(Timeout::Forever), Err(Error::InvalidContext));
        assert!(!interrupt::interrupts_enabled());
    });

    stage(&mut uart, 3);
    let owner = spawn(0, "timed owner", 20, timed_owner, 0);
    ready.take(Timeout::Forever).unwrap();
    assert_eq!(A.try_lock().err(), Some(Error::WouldBlock));
    assert_eq!(
        A.lock_timeout(Timeout::Ticks(2)).err(),
        Some(Error::Timeout)
    );
    assert_eq!(runtime::task_priority(owner), Ok(20));
    reply.give().unwrap();
    let first = reclaim(&mut uart, owner);

    stage(&mut uart, 4);
    let root = reuse(first, "root owner", 20, root_owner, 0);
    ready.take(Timeout::Forever).unwrap();
    let chain = spawn(1, "intermediate", 6, intermediate_owner, 0);
    ready.take(Timeout::Forever).unwrap();
    let competitor = spawn(2, "medium", 10, medium, 0);
    assert_eq!(*A.lock_timeout(Timeout::Ticks(10)).unwrap(), 65);
    let first = reclaim(&mut uart, root);
    let second = reclaim(&mut uart, chain);
    let third = reclaim(&mut uart, competitor);

    stage(&mut uart, 6);
    assert_eq!(ready.take(Timeout::NoWait), Err(Error::WouldBlock));
    ready.give().unwrap();
    assert_eq!(ready.give(), Err(Error::Overflow));
    ready.take(Timeout::NoWait).unwrap();
    stage(&mut uart, 7);
    let counting = Semaphore::new(2, 3).unwrap();
    counting.give().unwrap();
    assert_eq!(counting.give(), Err(Error::Overflow));
    for _ in 0..3 {
        counting.take(Timeout::NoWait).unwrap();
    }
    assert_eq!(counting.take(Timeout::NoWait), Err(Error::WouldBlock));

    stage(&mut uart, 8);
    assert_eq!(ready.give_from_isr(), Err(Error::InvalidContext));
    systick::stop();
    let irq_task = reuse(first, "IRQ give", 15, dispatch_irq, 0);
    ready.take(Timeout::Forever).unwrap();
    record_irq_arrival();
    systick::start(hclk, TICK_HZ).unwrap();
    let first = reclaim(&mut uart, irq_task);

    stage(&mut uart, 9);
    event.set(5).unwrap();
    assert_eq!(event.wait_any(7, false, Timeout::NoWait), Ok(5));
    assert_eq!(event.get(), Ok(5));
    event.clear(4).unwrap();
    assert_eq!(event.get(), Ok(1));
    event.set(4).unwrap();
    stage(&mut uart, 10);
    assert_eq!(
        event.wait_all(7, false, Timeout::NoWait),
        Err(Error::WouldBlock)
    );
    event.set(2).unwrap();
    assert_eq!(event.wait_all(7, true, Timeout::NoWait), Ok(7));
    assert_eq!(event.get(), Ok(0));
    stage(&mut uart, 11);
    let a = reuse(first, "event first", 8, event_waiter, 0);
    ready.take(Timeout::Forever).unwrap();
    let b = reuse(second, "event second", 9, event_waiter, 1);
    ready.take(Timeout::Forever).unwrap();
    event.set(4).unwrap();
    let first = reclaim(&mut uart, a);
    assert_eq!(COMPLETIONS.load(Relaxed), 1);
    assert_eq!(runtime::state(b), Ok(State::Blocked));
    event.set(4).unwrap();
    let _second = reclaim(&mut uart, b);
    assert_eq!(COMPLETIONS.swap(0, Relaxed), 3);

    stage(&mut uart, 12);
    systick::stop();
    let irq_task = reuse(first, "IRQ event", 15, dispatch_irq, 0);
    assert_eq!(event.wait_all(0x10, true, Timeout::Forever), Ok(0x10));
    record_irq_arrival();
    systick::start(hclk, TICK_HZ).unwrap();
    let mut first = reclaim(&mut uart, irq_task);
    assert_ne!(a, irq_task);
    assert!(runtime::wake(a).is_err());
    assert_eq!(IRQ_COUNT.load(Relaxed), 2);

    for (race, tick_priority, expected) in [(131, 14, Ok(0x10)), (132, 2, Err(Error::Timeout))] {
        stage(&mut uart, race);
        systick::stop();
        SystemException::SysTick.set_priority(Priority::new(tick_priority).unwrap());
        let notifier = reuse(first, "deadline race", 15, dispatch_race, 0);
        assert_eq!(event.wait_any(0x10, true, Timeout::Ticks(1)), expected);
        let remaining = if expected.is_ok() { 0 } else { 0x10 };
        assert_eq!(event.get(), Ok(remaining));
        event.clear(0x10).unwrap();
        SystemException::SysTick.set_priority(Priority::new(14).unwrap());
        systick::start(hclk, TICK_HZ).unwrap();
        first = reclaim(&mut uart, notifier);
    }
    assert_eq!(IRQ_COUNT.load(Relaxed), 4);

    stage(&mut uart, 15);
    assert_eq!(runtime::sync::check_exit(), Ok(()));
    let cancelled = reuse(first, "cancelled waiter", 15, cancelled_waiter, 0);
    ready.take(Timeout::Forever).unwrap();
    runtime::sleep_ticks(1).unwrap();
    runtime::sync::cancel(cancelled).unwrap();
    assert_eq!(runtime::sync::cancel(cancelled), Err(Error::InvalidTask));
    let first = reclaim(&mut uart, cancelled);

    stage(&mut uart, 16);
    let peer = reuse(third, "stress peer", 2, stress_peer, 0);
    for iteration in 0..PAIRS {
        wait_for_receiver(peer);
        request.give().unwrap();
        reply.take(Timeout::Forever).unwrap();
        COMPLETIONS.fetch_add(1, Relaxed);
        *A.lock().unwrap() += 1;
        if iteration % 1024 == 0 {
            assert!(runtime::consistent());
            let block = pool.allocate().unwrap();
            // SAFETY: This is a live block from this exact pool allocation.
            unsafe { pool.deallocate(block) }.unwrap();
            #[cfg(feature = "heap-tlsf")]
            core::hint::black_box(alloc::boxed::Box::new(iteration));
        }
    }
    let _third = reclaim(&mut uart, peer);
    let handoffs = COMPLETIONS.load(Relaxed);
    assert_eq!(handoffs, 1_000_000);
    assert_eq!(*A.lock().unwrap(), 65 + handoffs);

    stage(&mut uart, 17);
    let probe = reuse(first, "PSP measurement", 15, stack_probe, 0);
    assert_ne!(probe, cancelled);
    assert_eq!(runtime::sync::cancel(cancelled), Err(Error::InvalidTask));
    let _ = reclaim(&mut uart, probe);
    assert_eq!(pool.stats().used, 0);
    assert!(runtime::IDLE_ENTRIES.load(Relaxed) > 0);
    assert_eq!(
        context::main_stack_pointer(),
        memory::regions().main_stack.end
    );
    let idle = runtime::idle_usage();
    let msp = crate::m3::measure_stack(&memory::regions());
    assert!(idle.canary_intact && idle.pointer_valid && msp.canary_intact && msp.pointer_valid);
    #[cfg(feature = "heap-tlsf")]
    {
        let heap = crate::m3::heap_stats();
        assert_eq!(heap.allocated_blocks, 0);
        assert_eq!(heap.used, 0);
        if let Some(out) = uart.as_mut() {
            let _ = writeln!(out, "[M6] TLSF {heap:?}\r");
        }
    }
    metrics::freeze_and_report(uart.as_mut());
    if let Some(out) = uart.as_mut() {
        let _ = writeln!(
            out,
            "[M6] handoffs={handoffs} PSP-controller={} PSP-worker-max={} PSP-idle={} MSP={}\r",
            CONTROLLER_PEAK.load(Relaxed),
            WORKER_PEAK.load(Relaxed),
            idle.peak_used,
            msp.peak_used
        );
        let _ = writeln!(out, "[M6] PASS\r");
    }
    interrupt::dmb();
    M6_STATUS.store(0x4d36_5041, Relaxed);
    let mut on = true;
    loop {
        led.set(on);
        on = !on;
        runtime::sleep_ticks(500).unwrap();
    }
}

#[unsafe(no_mangle)]
static M6_STATUS: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
static M6_LAYOUT: [u32; 9] = [
    size_of::<TaskId>() as u32,
    runtime::TCB_BYTES as u32,
    runtime::SCHEDULER_BYTES as u32,
    runtime::SYNC_LAYOUT[0] as u32,
    runtime::SYNC_LAYOUT[1] as u32,
    runtime::SYNC_LAYOUT[2] as u32,
    size_of::<Mutex<()>>() as u32,
    size_of::<Semaphore>() as u32,
    size_of::<EventFlags>() as u32,
];
