// SPDX-License-Identifier: Apache-2.0
//! Fixed-memory DWT sampling for the validation image.

use anova_cortex_m::{context::timing, cycles::CycleCounter, interrupt};
use core::{
    cell::UnsafeCell,
    fmt::Write,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

#[cfg(not(feature = "m7"))]
const LIMIT: usize = 64;
#[cfg(feature = "m7")]
const LIMIT: usize = 32;
const LABELS: &[&str] = &[
    "select",
    "PendSV-software",
    "ready",
    "IRQ-wake",
    "SysTick",
    "transaction",
    "idle-dispatch",
    #[cfg(feature = "m6")]
    "MutexLock",
    #[cfg(feature = "m6")]
    "CounterRead",
    #[cfg(feature = "m6")]
    "MutexHandoff",
    #[cfg(feature = "m6")]
    "MutexBlock",
    #[cfg(feature = "m6")]
    "MutexUnlock",
    #[cfg(feature = "m6")]
    "SyncBlock",
    #[cfg(feature = "m6")]
    "SemaphoreTake",
    #[cfg(feature = "m6")]
    "SemaphoreGive",
    #[cfg(feature = "m6")]
    "SemaphoreIrq",
    #[cfg(feature = "m6")]
    "EventWait",
    #[cfg(feature = "m6")]
    "EventSet",
    #[cfg(feature = "m6")]
    "EventIrq",
    #[cfg(feature = "m7")]
    "QueueSend",
    #[cfg(feature = "m7")]
    "QueueReceive",
    #[cfg(feature = "m7")]
    "QueueFull",
    #[cfg(feature = "m7")]
    "QueueEmpty",
    #[cfg(feature = "m7")]
    "QueueHandoff",
    #[cfg(feature = "m7")]
    "QueueBlock",
    #[cfg(feature = "m7")]
    "QueueTimeout",
    #[cfg(feature = "m7")]
    "QueueCancel",
    #[cfg(feature = "m7")]
    "QueueIrq",
    #[cfg(feature = "m7")]
    "TimerStart",
    #[cfg(feature = "m7")]
    "TimerStop",
    #[cfg(feature = "m7")]
    "TimerRestart",
    #[cfg(feature = "m7")]
    "TimerExpire",
    #[cfg(feature = "m7")]
    "TimerExpireMultiple",
    #[cfg(feature = "m7")]
    "TimerWake",
    #[cfg(feature = "m7")]
    "CallbackLatency",
];
const KINDS: usize = LABELS.len();

#[repr(usize)]
#[derive(Clone, Copy)]
pub enum Kind {
    Select,
    PendSv,
    Ready,
    Irq,
    Tick,
    Transaction,
    Idle,
    #[cfg(feature = "m6")]
    MutexLock,
    #[cfg(feature = "m6")]
    CounterRead,
    #[cfg(feature = "m6")]
    MutexHandoff,
    #[cfg(feature = "m6")]
    MutexBlock,
    #[cfg(feature = "m6")]
    MutexUnlock,
    #[cfg(feature = "m6")]
    SyncBlock,
    #[cfg(feature = "m6")]
    SemaphoreTake,
    #[cfg(feature = "m6")]
    SemaphoreGive,
    #[cfg(feature = "m6")]
    SemaphoreIrq,
    #[cfg(feature = "m6")]
    EventWait,
    #[cfg(feature = "m6")]
    EventSet,
    #[cfg(feature = "m6")]
    EventIrq,
    #[cfg(feature = "m7")]
    QueueSend,
    #[cfg(feature = "m7")]
    QueueReceive,
    #[cfg(feature = "m7")]
    QueueFull,
    #[cfg(feature = "m7")]
    QueueEmpty,
    #[cfg(feature = "m7")]
    QueueHandoff,
    #[cfg(feature = "m7")]
    QueueBlock,
    #[cfg(feature = "m7")]
    QueueTimeout,
    #[cfg(feature = "m7")]
    QueueCancel,
    #[cfg(feature = "m7")]
    QueueIrq,
    #[cfg(feature = "m7")]
    TimerStart,
    #[cfg(feature = "m7")]
    TimerStop,
    #[cfg(feature = "m7")]
    TimerRestart,
    #[cfg(feature = "m7")]
    TimerExpire,
    #[cfg(feature = "m7")]
    TimerExpireMultiple,
    #[cfg(feature = "m7")]
    TimerWake,
    #[cfg(feature = "m7")]
    CallbackLatency,
}

#[derive(Clone, Copy)]
struct Samples {
    values: [u32; LIMIT],
    len: usize,
    #[cfg(feature = "m6")]
    max_observed: u32,
}

impl Samples {
    const EMPTY: Self = Self {
        values: [0; LIMIT],
        len: 0,
        #[cfg(feature = "m6")]
        max_observed: 0,
    };

    fn push(&mut self, value: u32) {
        #[cfg(feature = "m6")]
        {
            self.max_observed = self.max_observed.max(value);
        }
        if self.len < LIMIT {
            self.values[self.len] = value;
            self.len += 1;
        }
    }
}

struct Buffer(UnsafeCell<[Samples; KINDS]>);

// SAFETY: Writers are serialized by PRIMASK. After freeze only the reporting
// task reads the buffer. Terminal fault handlers never touch it.
unsafe impl Sync for Buffer {}

static BUFFER: Buffer = Buffer(UnsafeCell::new([Samples::EMPTY; KINDS]));
static ENABLED: AtomicBool = AtomicBool::new(false);

pub fn enable(counter: &CycleCounter) {
    timing::enable(counter);
    ENABLED.store(true, Relaxed);
}

#[cfg(feature = "m8")]
pub fn cycle_time() -> u32 {
    timing::time()
}

pub fn stamp() -> Option<u32> {
    ENABLED.load(Relaxed).then(timing::time)
}

pub fn record(kind: Kind, start: Option<u32>) {
    if let Some(start) = start {
        let elapsed = timing::time().wrapping_sub(start);
        add(kind, elapsed);
    }
}

pub fn pendsv_sample() {
    if ENABLED.load(Relaxed) {
        let [_, _, software] = timing::samples();
        add(Kind::PendSv, software);
    }
}

fn add(kind: Kind, elapsed: u32) {
    interrupt::critical_section(|| {
        if ENABLED.load(Relaxed) {
            // SAFETY: Mask held; this borrow ends before restoring PRIMASK.
            unsafe { (*BUFFER.0.get())[kind as usize].push(elapsed) };
        }
    });
}

pub fn freeze_and_report(mut output: Option<&mut impl Write>) {
    interrupt::critical_section(|| ENABLED.store(false, Relaxed));
    timing::disable();
    let milestone = if cfg!(feature = "m7") {
        "M7"
    } else if cfg!(feature = "m6") {
        "M6"
    } else {
        "M5"
    };
    for (index, label) in LABELS.iter().enumerate() {
        // SAFETY: The only writer is now disabled. Work on a local copy.
        let mut sample = unsafe { (*BUFFER.0.get())[index] };
        #[cfg(feature = "m6")]
        if *label == "transaction"
            && let Some(output) = output.as_mut()
        {
            let _ = writeln!(
                output,
                "[{milestone} PERF] transaction observed-max={}\r",
                sample.max_observed
            );
        }
        let values = &mut sample.values[..sample.len];
        if values.is_empty() {
            if let Some(output) = output.as_mut() {
                let _ = writeln!(output, "[{milestone} PERF] {label} n=0\r");
            }
            continue;
        }
        values.sort_unstable();
        let n = values.len();
        let mean = values.iter().map(|&v| u64::from(v)).sum::<u64>() / n as u64;
        let percentile = |p: usize| values[(p * n).div_ceil(100) - 1];
        let [min, max, p50, p95, p99] = [
            values[0],
            values[n - 1],
            percentile(50),
            percentile(95),
            percentile(99),
        ];
        // SAFETY: The reporting task is the sole writer and index < KINDS.
        unsafe {
            (&raw mut M5_PERF)
                .cast::<[u32; 7]>()
                .add(index)
                .write_volatile([min, max, mean as u32, p50, p95, p99, n as u32])
        };
        if let Some(output) = output.as_mut() {
            let _ = writeln!(
                output,
                "[{milestone} PERF] {label} min={min} max={max} mean={mean} p50={p50} p95={p95} p99={p99} n={n}\r"
            );
        }
    }
}

#[unsafe(no_mangle)]
static mut M5_PERF: [[u32; 7]; KINDS] = [[0; 7]; KINDS];

#[cfg(feature = "m7")]
pub fn m7_complete() -> bool {
    // SAFETY: This runs on the sole reporting task after freeze.
    let report = &raw const M5_PERF;
    let summaries = unsafe { &*report };
    summaries[Kind::QueueSend as usize..]
        .iter()
        .all(|row| row[6] != 0)
        && [
            Kind::PendSv,
            Kind::Tick,
            Kind::Transaction,
            Kind::CounterRead,
        ]
        .iter()
        .all(|kind| {
            let row = summaries[*kind as usize];
            row[6] != 0 && (matches!(kind, Kind::CounterRead) || row[1] != 0)
        })
}
