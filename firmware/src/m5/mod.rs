// SPDX-License-Identifier: Apache-2.0
//! Repeatable board workload for fixed-priority scheduling.

pub(crate) mod metrics;
pub(crate) mod runtime;

use anova_board::{Led, irq, memory, usart::Usart1};
use anova_cortex_m::{context, cycles::CycleCounter, interrupt, nvic::Priority, systick};
use anova_kernel::{
    memory::pool::MemoryPool,
    task::{Error as TaskError, State, TaskId, scheduler::QUANTUM, stack::StackStorage},
    time::TICK_HZ,
};
use core::{
    cell::UnsafeCell,
    fmt::Write,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

const IRQ: irq::Irq = irq::DMA1_CHANNEL2;
const CPU_BOUND: u32 = 0;
const IRQ_TEST: u32 = 1;
const TIMERS: u32 = 2;
const STRESS: u32 = 3;
const EXIT: u32 = 4;
const EACH: u32 = 500_001;

static PHASE: AtomicU32 = AtomicU32::new(CPU_BOUND);
static ENTERED: AtomicU32 = AtomicU32::new(0);
static FIRST_TICKS: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static WORK: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static TIMER_START: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static TIMER_END: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static TIMER_ORDER: AtomicU32 = AtomicU32::new(0);
static CONTROLLER_PEAK: AtomicU32 = AtomicU32::new(0);
static IRQ_COUNT: AtomicU32 = AtomicU32::new(0);
static IRQ_BEGIN: AtomicU32 = AtomicU32::new(0);
static REUSED: AtomicU32 = AtomicU32::new(0);

static mut CONTROLLER: StackStorage<768> = StackStorage([0; 768]);
static mut WORKERS: [StackStorage<256>; 3] = [const { StackStorage([0; 256]) }; 3];
static mut IDLE: StackStorage<128> = StackStorage([0; 128]);

struct Setup {
    ids: [TaskId; 4],
    led: Led,
    uart: Option<Usart1>,
    hclk: u32,
    pool: MemoryPool<'static>,
    counter: Option<CycleCounter>,
}

struct Handoff(UnsafeCell<Option<Setup>>);

// SAFETY: Boot writes once before SVC, and only the controller takes the
// setup. The interrupt reads its own immutable ID slot, published separately.
unsafe impl Sync for Handoff {}

static SETUP: Handoff = Handoff(UnsafeCell::new(None));
static mut IRQ_TARGET: Option<TaskId> = None;

core::arch::global_asm!(
    ".set M5_REGISTER_PROBE, 1",
    include_str!("../m4/probe.s"),
    options(raw)
);

unsafe extern "C" {
    fn m4_probe_registers(seed: u32) -> u32;
}

pub fn run(led: Led, uart: Option<Usart1>, hclk: u32, pool: MemoryPool<'static>) -> ! {
    let counter = CycleCounter::probe();
    if let Some(counter) = &counter {
        metrics::enable(counter);
    }
    // SAFETY: This one-shot boot owns disjoint static loans, and publishes
    // the setup and IRQ target before enabling the IRQ or entering SVC.
    let (ids, idle) = unsafe {
        let worker_storage = &raw mut WORKERS;
        let controller_storage = &raw mut CONTROLLER;
        let idle_storage = &raw mut IDLE;
        let [a, b, low] = &mut *worker_storage;
        let ids = [
            runtime::create_static("controller", 2, &mut (*controller_storage).0, controller, 0)
                .unwrap(),
            runtime::create_static("worker-a", 4, &mut a.0, worker, 0).unwrap(),
            runtime::create_static("worker-b", 4, &mut b.0, worker, 1).unwrap(),
            runtime::create_static("lower", 20, &mut low.0, lower, 0).unwrap(),
        ];
        (&raw mut IRQ_TARGET).write(Some(ids[0]));
        (ids, &mut (*idle_storage).0)
    };
    // SAFETY: The one-shot boot exclusively owns the handoff before SVC.
    unsafe {
        SETUP.0.get().write(Some(Setup {
            ids,
            led,
            uart,
            hclk,
            pool,
            counter,
        }))
    };
    IRQ.clear_pending();
    IRQ.set_priority(Priority::new(3).unwrap());
    IRQ.enable();
    runtime::start(idle).unwrap();
    anova_cortex_m::halt()
}

#[unsafe(no_mangle)]
extern "C" fn m4_irq() {
    let start = metrics::stamp();
    if !IRQ.is_active()
        || !memory::regions()
            .main_stack
            .contains(&context::main_stack_pointer())
        || runtime::block_current() != Err(runtime::Error::Caller)
    {
        anova_cortex_m::halt();
    }
    if let Some(start) = start {
        IRQ_BEGIN.store(start, Relaxed);
    }
    // SAFETY: The immutable ID was published before this IRQ was enabled.
    let id = unsafe { (&raw const IRQ_TARGET).read().unwrap() };
    IRQ_COUNT.fetch_add(1, Relaxed);
    if runtime::wake_from_isr(id).is_err() {
        anova_cortex_m::halt();
    }
}

extern "C" fn worker(argument: u32) {
    let index = argument as usize;
    let entered = ENTERED.fetch_add(1, Relaxed);
    assert_eq!(entered, argument, "initial ready FIFO");
    FIRST_TICKS[index].store(crate::m2::ticks(), Relaxed);
    while PHASE.load(Relaxed) == CPU_BOUND {
        WORK[index].fetch_add(1, Relaxed);
    }
    // The controller wakes each worker explicitly to run its timer.
    runtime::block_current().unwrap();
    assert_eq!(PHASE.load(Relaxed), TIMERS);
    TIMER_START[index].store(crate::m2::ticks(), Relaxed);
    runtime::sleep_ticks(3 + 4 * argument).unwrap();
    TIMER_END[index].store(crate::m2::ticks(), Relaxed);
    assert_eq!(TIMER_ORDER.fetch_add(1, Relaxed), argument);
    runtime::block_current().unwrap();
    assert_eq!(PHASE.load(Relaxed), STRESS);

    for iteration in 0..EACH {
        // SAFETY: Clear masks, valid PSP, and two equal-priority workers.
        // The assembly preserves AAPCS and verifies its resumed registers.
        let valid = unsafe { m4_probe_registers(iteration ^ (argument << 28)) };
        assert_eq!(valid, 1, "register frame");
        if iteration % 1024 == 0 {
            checks();
            metrics::pendsv_sample();
        }
    }
}

extern "C" fn lower(_: u32) {
    assert_eq!(PHASE.load(Relaxed), IRQ_TEST, "lower priority ran early");
    IRQ.set_pending();
    interrupt::synchronize();
    // The handler must preempt this task through PendSV with SysTick off.
    assert_eq!(PHASE.load(Relaxed), TIMERS);
    runtime::block_current().unwrap();
    assert_eq!(PHASE.load(Relaxed), EXIT);
    // SAFETY: Boot published this immutable controller ID before SVC.
    let controller = unsafe { (&raw const IRQ_TARGET).read().unwrap() };
    CONTROLLER_PEAK.store(checked_peak(controller) as u32, Relaxed);
}

fn checks() {
    let regions = memory::regions();
    assert!(context::uses_process_stack());
    assert!(regions.sram.contains(&context::process_stack_pointer()));
    // Thread runs on PSP. Exception return leaves the unused MSP at its top.
    assert_eq!(context::main_stack_pointer(), regions.main_stack.end);
    assert!(runtime::consistent());
}

extern "C" fn replacement(argument: u32) {
    assert_eq!(argument, 0xcafe);
    checks();
    REUSED.fetch_add(1, Relaxed);
}

fn checked_peak(id: TaskId) -> usize {
    let stack = runtime::usage(id).unwrap();
    assert!(stack.canary_intact && stack.pointer_valid && stack.peak_used > context::FRAME_BYTES);
    stack.peak_used
}

extern "C" fn controller(_: u32) {
    // SAFETY: This is the sole consumer, after SVC. No reference escapes.
    let Setup {
        ids,
        mut led,
        mut uart,
        hclk,
        mut pool,
        counter,
    } = unsafe { (&mut *SETUP.0.get()).take().unwrap() };
    let [self_id, a, b, low] = ids;
    assert_eq!(runtime::current_task().unwrap(), Some(self_id));
    assert_eq!(runtime::task_priority(self_id).unwrap(), 2);
    assert_eq!(runtime::wake_from_isr(a), Err(runtime::Error::Caller));
    assert_eq!(runtime::block_if(|| false), Ok(false));
    interrupt::critical_section(|| {
        assert_eq!(runtime::block_current(), Err(runtime::Error::Caller));
    });
    interrupt::with_priority_ceiling(Priority::new(15).unwrap(), || {
        assert_eq!(runtime::sleep_ticks(1), Err(runtime::Error::Caller));
    });
    checks();
    let floor = runtime::SWITCHES.load(Relaxed);
    if let Some(out) = uart.as_mut() {
        let _ = writeln!(
            out,
            "[M5] HCLK={hclk} TLSF={} DWT={} TCB={} scheduler={} wrap={}\r",
            cfg!(feature = "heap-tlsf"),
            counter.is_some(),
            runtime::TCB_BYTES,
            runtime::SCHEDULER_BYTES,
            cfg!(feature = "m5-test-wrap")
        );
    }
    runtime::watch(self_id);
    let before = crate::m2::ticks();
    systick::start(hclk, TICK_HZ).unwrap();
    runtime::yield_now().unwrap();
    while crate::m2::ticks().wrapping_sub(before) < 2 {
        core::hint::spin_loop();
    }
    assert_eq!(ENTERED.load(Relaxed), 0);
    assert_eq!(runtime::SWITCHES.load(Relaxed), floor);
    let begin = crate::m2::ticks();
    runtime::sleep_ms(22).unwrap();
    runtime::record_arrival();
    let end = crate::m2::ticks();
    assert!((22..=24).contains(&end.wrapping_sub(begin)));
    if cfg!(feature = "m5-test-wrap") {
        assert!(end < before);
    }
    let first = FIRST_TICKS.each_ref().map(|t| t.load(Relaxed));
    assert_eq!(first[1].wrapping_sub(first[0]), u32::from(QUANTUM));
    let work = WORK.each_ref().map(|n| n.load(Relaxed));
    assert!(work.iter().all(|&n| n > 0));
    assert!(runtime::SWITCHES.load(Relaxed).wrapping_sub(floor) >= 6);

    // Shut off the tick so a missed IRQ dispatch cannot be rescued by it.
    systick::stop();
    PHASE.store(IRQ_TEST, Relaxed);
    runtime::block_current().unwrap();
    let irq_begin = counter.as_ref().map(|_| IRQ_BEGIN.load(Relaxed));
    metrics::record(metrics::Kind::Irq, irq_begin);
    assert_eq!(IRQ_COUNT.load(Relaxed), 1);
    IRQ.disable();
    assert_eq!(
        runtime::wake(self_id),
        Err(runtime::Error::Task(TaskError::InvalidState))
    );
    for id in [a, b] {
        assert_eq!(runtime::state(id), Ok(State::Blocked));
        runtime::wake(id).unwrap();
        assert_eq!(
            runtime::wake(id),
            Err(runtime::Error::Task(TaskError::InvalidState))
        );
    }
    PHASE.store(TIMERS, Relaxed);
    let idle_count = runtime::IDLE_ENTRIES.load(Relaxed);
    systick::start(hclk, TICK_HZ).unwrap();
    runtime::sleep_ticks(14).unwrap();
    runtime::record_arrival();
    assert_eq!(TIMER_ORDER.load(Relaxed), 2);
    let deadlines = core::array::from_fn::<_, 2, _>(|i| {
        TIMER_END[i]
            .load(Relaxed)
            .wrapping_sub(TIMER_START[i].load(Relaxed))
    });
    assert!((3..=4).contains(&deadlines[0]) && (7..=8).contains(&deadlines[1]));
    assert!(runtime::IDLE_ENTRIES.load(Relaxed).wrapping_sub(idle_count) >= 3);

    PHASE.store(STRESS, Relaxed);
    runtime::wake(a).unwrap();
    runtime::wake(b).unwrap();
    let start = runtime::SWITCHES.load(Relaxed);
    let mut pool_checks = 0u32;
    while [a, b]
        .iter()
        .any(|&id| runtime::state(id) != Ok(State::Terminated))
    {
        let block = pool.allocate().unwrap();
        runtime::sleep_ticks(25).unwrap();
        assert!(pool.index(block).is_some());
        // SAFETY: This exact allocated block still belongs to the held pool.
        unsafe { pool.deallocate(block) }.unwrap();
        #[cfg(feature = "heap-tlsf")]
        core::hint::black_box(alloc::boxed::Box::new(pool_checks));
        pool_checks += 1;
    }
    let switches = runtime::SWITCHES.load(Relaxed).wrapping_sub(start);
    assert!(switches >= 1_000_000);
    assert_eq!(pool.stats().used, 0);
    let peaks = [checked_peak(a), checked_peak(b)];
    assert_eq!(runtime::state(a), Ok(State::Terminated));
    assert_eq!(runtime::state(b), Ok(State::Terminated));
    let words = runtime::reap(a).unwrap();
    let _words = runtime::reap(b).unwrap();
    let new = runtime::create_static("replacement", 0, words, replacement, 0xcafe).unwrap();
    assert_ne!(a, new);
    assert_eq!(REUSED.load(Relaxed), 1, "high priority create must preempt");
    assert_eq!(
        runtime::wake(a),
        Err(runtime::Error::Task(TaskError::UnknownTask))
    );
    let replacement_peak = checked_peak(new);
    let _words = runtime::reap(new).unwrap();
    PHASE.store(EXIT, Relaxed);
    runtime::wake(low).unwrap();
    while runtime::state(low) != Ok(State::Terminated) {
        runtime::sleep_ticks(3).unwrap();
    }
    let controller_peak = CONTROLLER_PEAK.load(Relaxed);
    let lower_peak = checked_peak(low);
    let _words = runtime::reap(low).unwrap();
    let idle = runtime::idle_usage();
    let msp = crate::m3::measure_stack(&memory::regions());
    assert!(idle.canary_intact && idle.pointer_valid && msp.canary_intact && msp.pointer_valid);
    checks();

    metrics::freeze_and_report(uart.as_mut());
    if let Some(out) = uart.as_mut() {
        let _ = writeln!(
            out,
            "[M5 PASS] switches={switches} work={work:?} deadlines={deadlines:?} IRQ=1 pool_checks={pool_checks}\r"
        );
        let _ = writeln!(
            out,
            "[M5 PASS] stack peaks workers={peaks:?} lower={lower_peak} replacement={replacement_peak} controller={controller_peak} idle={} MSP={}\r",
            idle.peak_used, msp.peak_used
        );
    }
    // SAFETY: The controller is the sole writer. The debugger reads this
    // record only after the completion word has been published.
    unsafe {
        (&raw mut M5_SUMMARY).write_volatile([
            hclk,
            u32::from(cfg!(feature = "heap-tlsf")),
            u32::from(cfg!(feature = "m5-test-wrap")),
            switches,
            work[0],
            work[1],
            deadlines[0],
            deadlines[1],
            IRQ_COUNT.load(Relaxed),
            runtime::IDLE_ENTRIES.load(Relaxed),
            peaks[0] as u32,
            peaks[1] as u32,
            lower_peak as u32,
            replacement_peak as u32,
            controller_peak,
            idle.peak_used as u32,
            msp.peak_used as u32,
            runtime::SCHEDULER_BYTES as u32,
            runtime::TCB_BYTES as u32,
            pool_checks,
        ]);
    }
    interrupt::dmb();
    M5_COMPLETE.store(0x4d35_5041, Relaxed);
    let mut on = true;
    loop {
        led.set(on);
        on = !on;
        runtime::sleep_ms(500).unwrap();
    }
}

#[unsafe(no_mangle)]
static M5_COMPLETE: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
static mut M5_SUMMARY: [u32; 20] = [0; 20];
