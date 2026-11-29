// SPDX-License-Identifier: Apache-2.0
//! Single-core Cortex-M task runtime for the portable scheduler.

use super::metrics::{self, Kind};
use crate::{m2, task_context::Context};
use anova_cortex_m::{context, interrupt, nvic};
#[cfg(not(feature = "m6"))]
use anova_kernel::task::scheduler::Wait;
use anova_kernel::{
    memory::stack::StackStats,
    task::{Error as TaskError, State, TaskId, scheduler::Scheduler, stack::Stack},
};
use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

const CAPACITY: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Caller,
    #[cfg(not(feature = "m6"))]
    NotStarted,
    Started,
    InvalidStack,
    Task(TaskError),
}

impl From<TaskError> for Error {
    fn from(error: TaskError) -> Self {
        Self::Task(error)
    }
}

#[derive(PartialEq, Eq)]
enum Boot {
    Fresh,
    Armed,
    Running,
}

struct Runtime {
    tasks: Scheduler<Context, CAPACITY>,
    idle: Option<Context>,
    boot: Boot,
    watch: Option<TaskId>,
    ready_at: Option<u32>,
    idle_at: Option<u32>,
    #[cfg(feature = "m7")]
    timers: m7::Service,
}

struct CoreLocal(UnsafeCell<Runtime>);

// SAFETY: PRIMASK excludes all configurable handlers, and terminal NMI and
// fault handlers never borrow this state. No runtime reference escapes.
unsafe impl Sync for CoreLocal {}

static RUNTIME: CoreLocal = CoreLocal(UnsafeCell::new(Runtime {
    tasks: Scheduler::new(),
    idle: None,
    boot: Boot::Fresh,
    watch: None,
    ready_at: None,
    idle_at: None,
    #[cfg(feature = "m7")]
    timers: m7::Service::new(),
}));

pub static SWITCHES: AtomicU32 = AtomicU32::new(0);
pub static IDLE_ENTRIES: AtomicU32 = AtomicU32::new(0);
pub const SCHEDULER_BYTES: usize = size_of::<Scheduler<Context, CAPACITY>>();
pub const TCB_BYTES: usize = size_of::<anova_kernel::task::Task<Context>>();

#[cfg(feature = "m6")]
pub const SYNC_LAYOUT: [usize; 3] = Scheduler::<Context, CAPACITY>::sync_layout();

fn locked<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    debug_assert!(!interrupt::interrupts_enabled());
    // SAFETY: All sites hold PRIMASK and the supplied internal callbacks do
    // not re-enter the runtime or export references.
    f(unsafe { &mut *RUNTIME.0.get() })
}

fn with<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    interrupt::critical_section(|| locked(f))
}

fn update<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    interrupt::critical_section(|| update_locked(f))
}

fn update_locked<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    let start = metrics::stamp();
    let (result, pend) = locked(|rt| {
        let result = f(rt);
        (
            result,
            rt.boot == Boot::Running && rt.tasks.needs_dispatch(),
        )
    });
    if pend {
        nvic::pend_pendsv();
    }
    metrics::record(Kind::Transaction, start);
    result
}

fn check_thread() -> Result<(), Error> {
    if interrupt::in_interrupt_context() {
        return Err(Error::Caller);
    }
    Ok(())
}

fn check_unmasked() -> Result<(), Error> {
    check_thread()?;
    if !interrupt::interrupts_enabled() || interrupt::basepri() != 0 || !context::faultmask_clear()
    {
        return Err(Error::Caller);
    }
    Ok(())
}

pub fn create_static(
    name: &'static str,
    priority: u8,
    storage: &'static mut [u32],
    entry: context::Entry,
    argument: u32,
) -> Result<TaskId, (Error, &'static mut [u32])> {
    if let Err(error) = check_thread() {
        return Err((error, storage));
    }
    #[cfg(feature = "m7")]
    if priority == 0 {
        return Err((Error::Caller, storage));
    }
    let stack = Stack::new(storage).map_err(|storage| (Error::InvalidStack, storage))?;
    let candidate = Context::new(stack, entry, exit, argument);
    update(|rt| rt.tasks.create(name, priority, candidate)).map_err(|(error, candidate)| {
        // SAFETY: Failed creation never published this exclusive storage.
        (error.into(), unsafe { candidate.stack.into_storage() })
    })
}

pub fn start(storage: &'static mut [u32]) -> Result<(), (Error, &'static mut [u32])> {
    let check = check_unmasked().and_then(|()| {
        if context::uses_process_stack() || with(|rt| rt.boot != Boot::Fresh) {
            return Err(Error::Started);
        }
        Ok(())
    });
    if let Err(error) = check {
        return Err((error, storage));
    }
    let stack = Stack::new(storage).map_err(|storage| (Error::InvalidStack, storage))?;
    let idle = Context::new(stack, idle, exit, 0);
    with(|rt| {
        rt.idle = Some(idle);
        rt.boot = Boot::Armed;
    });
    // SAFETY: One-shot unmasked Thread/MSP entry. All task data is static.
    unsafe { context::start() }
}

pub fn current_task() -> Result<Option<TaskId>, Error> {
    check_thread()?;
    Ok(with(|rt| rt.tasks.current()))
}

pub fn task_priority(id: TaskId) -> Result<u8, Error> {
    check_thread()?;
    Ok(with(|rt| rt.tasks.priority(id))?)
}

pub fn state(id: TaskId) -> Result<State, Error> {
    check_thread()?;
    Ok(with(|rt| rt.tasks.get(id).map(|task| task.state()))?)
}

pub fn usage(id: TaskId) -> Result<StackStats, Error> {
    check_thread()?;
    with(|rt| {
        let task = rt.tasks.get(id)?;
        if task.state() == State::Running {
            return Err(TaskError::InvalidState.into());
        }
        // SAFETY: The task is on a different PSP and cannot execute while
        // PendSV is masked. The loan remains owned by its context.
        Ok(unsafe { task.context.stack.usage(task.context.sp) })
    })
}

pub fn idle_usage() -> StackStats {
    with(|rt| {
        assert!(rt.tasks.current().is_some());
        let idle = rt.idle.as_ref().unwrap();
        // SAFETY: A normal task holds PRIMASK and Idle's PSP is inactive.
        unsafe { idle.stack.usage(idle.sp) }
    })
}

pub fn consistent() -> bool {
    with(|rt| rt.tasks.consistent())
}

pub fn reap(id: TaskId) -> Result<&'static mut [u32], Error> {
    check_thread()?;
    let task = with(|rt| rt.tasks.reap(id))?;
    // SAFETY: Thread can resume only after PendSV committed the replacement
    // PSP. The retired ID can no longer reach the stack.
    Ok(unsafe { task.stack.into_storage() })
}

pub fn yield_now() -> Result<(), Error> {
    check_unmasked()?;
    Ok(update(|rt| rt.tasks.yield_current())?)
}

pub fn sleep_ticks(ticks: u32) -> Result<(), Error> {
    check_unmasked()?;
    #[cfg(feature = "m7")]
    m7::check_wait(ticks == 0)?;
    Ok(update(|rt| rt.tasks.sleep_current(m2::ticks(), ticks))?)
}

#[cfg(not(feature = "m6"))]
pub fn sleep_ms(ms: u32) -> Result<(), Error> {
    sleep_ticks(ms)
}

#[cfg(not(feature = "m6"))]
pub fn block_current() -> Result<(), Error> {
    block_if(|| true).map(|_| ())
}

/// Evaluate a bounded predicate with configurable interrupts masked and
/// publish the wait before restoring the mask. M6 may check synchronization
/// state here using the same PRIMASK discipline. A notifier must update that
/// state before waking the task. Recheck the predicate after resuming.
#[cfg(not(feature = "m6"))]
pub fn block_if(should_wait: impl FnOnce() -> bool) -> Result<bool, Error> {
    check_unmasked()?;
    interrupt::critical_section(|| {
        if !locked(|rt| rt.tasks.current().is_some()) {
            return Err(Error::NotStarted);
        }
        if !should_wait() {
            return Ok(false);
        }
        update_locked(|rt| rt.tasks.block_current(Wait::External))?;
        Ok(true)
    })
}

pub fn wake(id: TaskId) -> Result<(), Error> {
    check_thread()?;
    #[cfg(feature = "m7")]
    if m7::service_task() == Some(id) {
        return Err(Error::Caller);
    }
    Ok(update(|rt| rt.tasks.wake(id))?)
}

#[cfg(not(feature = "m6"))]
pub fn wake_from_isr(id: TaskId) -> Result<(), Error> {
    // Only ordinary configurable external IRQs may use this API.
    if interrupt::exception_number() < 16 {
        return Err(Error::Caller);
    }
    #[cfg(feature = "m7")]
    if m7::service_task() == Some(id) {
        return Err(Error::Caller);
    }
    Ok(update(|rt| rt.tasks.wake(id))?)
}

pub fn watch(id: TaskId) {
    with(|rt| {
        rt.watch = Some(id);
        rt.ready_at = None;
        rt.idle_at = None;
    });
}

pub fn record_arrival() {
    let (ready, idle) = with(|rt| (rt.ready_at.take(), rt.idle_at.take()));
    metrics::record(Kind::Ready, ready);
    metrics::record(Kind::Idle, idle);
}

#[unsafe(no_mangle)]
extern "C" fn m5_probe_rotate() {
    checked(locked(|rt| rt.tasks.yield_current().is_ok()), 5);
}

pub fn tick(now: u32, start: Option<u32>) {
    update(|rt| {
        if rt.boot == Boot::Running {
            let blocked = rt.watch.filter(|&id| {
                rt.tasks
                    .get(id)
                    .is_ok_and(|task| task.state() == State::Blocked)
            });
            rt.tasks.tick(now);
            #[cfg(feature = "m7")]
            m7::tick(rt, now);
            if blocked.is_some_and(|id| {
                rt.tasks
                    .get(id)
                    .is_ok_and(|task| task.state() == State::Ready)
            }) {
                rt.ready_at = metrics::stamp();
            }
        }
    });
    metrics::record(Kind::Tick, start);
}

fn checked(valid: bool, stage: u32) {
    if !valid {
        M5_REJECTED_CONTEXT.store(stage, Relaxed);
        anova_cortex_m::halt();
    }
}

#[unsafe(no_mangle)]
static M5_REJECTED_CONTEXT: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
extern "C" fn m4_first() -> usize {
    locked(|rt| {
        checked(rt.boot == Boot::Armed, 1);
        let next = rt.tasks.dispatch();
        let target = match next {
            Some(id) => &rt.tasks.get(id).unwrap().context,
            None => rt.idle.as_ref().unwrap(),
        };
        checked(target.valid(target.sp), 2);
        rt.boot = Boot::Running;
        target.sp
    })
}

#[unsafe(no_mangle)]
extern "C" fn m4_select(psp: usize) -> usize {
    locked(|rt| {
        if rt.boot != Boot::Running {
            return 0;
        }
        let previous = rt.tasks.current();
        let saved = psp.wrapping_sub(context::SOFTWARE_BYTES);
        let outgoing = match previous {
            Some(id) => rt.tasks.context_mut(id).unwrap(),
            None => rt.idle.as_mut().unwrap(),
        };
        checked(outgoing.valid(saved), 3);
        outgoing.sp = saved;
        let start = metrics::stamp();
        let next = rt.tasks.dispatch();
        if previous.is_none() && next.is_some() && next == rt.watch {
            rt.idle_at = start;
        }
        metrics::record(Kind::Select, start);
        if previous == next {
            return 0;
        }
        let target = match next {
            Some(id) => &rt.tasks.get(id).unwrap().context,
            None => rt.idle.as_ref().unwrap(),
        };
        checked(target.valid(target.sp), 4);
        SWITCHES.fetch_add(1, Relaxed);
        if next.is_none() {
            IDLE_ENTRIES.fetch_add(1, Relaxed);
        }
        target.sp
    })
}

extern "C" fn exit() -> ! {
    #[cfg(feature = "m6")]
    if sync::check_exit().is_err() {
        panic!("M6 task exited with mutex ownership or unconsumed synchronization result");
    }
    if check_unmasked()
        .and_then(|()| update(|rt| rt.tasks.exit_current()).map_err(Into::into))
        .is_err()
    {
        anova_cortex_m::halt();
    }
    loop {
        core::hint::spin_loop();
    }
}

extern "C" fn idle(_: u32) {
    loop {
        interrupt::critical_section(|| {
            if !locked(|rt| rt.tasks.needs_dispatch()) {
                // SAFETY: PRIMASK is set, the scheduler always enters Idle
                // with BASEPRI/FAULTMASK clear, and SysTick remains enabled.
                unsafe { interrupt::wait_masked() };
            } else {
                nvic::pend_pendsv();
            }
        });
    }
}

#[cfg(feature = "m6")]
#[path = "../m6/sync.rs"]
pub mod sync;

#[cfg(feature = "m7")]
#[path = "../m7/runtime.rs"]
pub mod m7;
