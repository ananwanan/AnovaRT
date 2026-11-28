// SPDX-License-Identifier: Apache-2.0
//! STM32 task and IRQ entry points for the portable IPC and timer transactions.

use super::{Boot, Runtime, check_thread, check_unmasked, update, with};
use crate::{
    m2,
    scheduled::metrics::{self, Kind},
    task_context::Context,
};
use anova_cortex_m::{interrupt, nvic::is_external_exception};
use anova_kernel::task::TaskId;
use anova_kernel::task::scheduler::{Wait, sync::ipc, timer};
use anova_kernel::task::stack::Stack;

pub use anova_kernel::task::scheduler::sync::Timeout;
pub use ipc::{Error, Message, QueueStatus};
pub use timer::{Callback, Mode, TimerId};

#[derive(Clone, Copy)]
pub struct Queue(ipc::Queue);

impl Queue {
    pub fn new(capacity: usize) -> Result<Self, Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        update(|rt| rt.tasks.register_queue(capacity)).map(Self)
    }

    pub fn status(self) -> Result<QueueStatus, Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        with(|rt| rt.tasks.queue_status(self.0))
    }

    pub fn try_send(self, message: Message) -> Result<(), Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.try_send(self.0, message);
            measure_send(result, start);
            result.map(|_| ())
        })
    }

    pub fn try_receive(self) -> Result<Message, Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.try_receive(self.0);
            measure_receive(result, start);
            result
        })
    }

    pub fn try_send_from_isr(self, message: Message) -> Result<(), Error> {
        if !is_external_exception(interrupt::exception_number()) {
            return Err(Error::InvalidContext);
        }
        update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.try_send(self.0, message);
            metrics::record(Kind::QueueIrq, start);
            result.map(|_| ())
        })
    }

    pub fn send(self, message: Message, timeout: Timeout) -> Result<(), Error> {
        check_ipc_wait(timeout)?;
        let wait_start = metrics::stamp();
        match update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.begin_send(self.0, message, timeout, m2::ticks());
            match result {
                Ok(ipc::Begin::Pending(_)) => metrics::record(Kind::QueueBlock, start),
                Ok(ipc::Begin::Complete(delivery)) => measure_send(Ok(delivery), start),
                Err(error) => measure_send(Err(error), start),
            }
            result
        })? {
            ipc::Begin::Complete(_) => Ok(()),
            ipc::Begin::Pending(task) => finish(task, wait_start).map(|_| ()),
        }
    }

    pub fn receive(self, timeout: Timeout) -> Result<Message, Error> {
        check_ipc_wait(timeout)?;
        let wait_start = metrics::stamp();
        match update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.begin_receive(self.0, timeout, m2::ticks());
            match result {
                Ok(ipc::Begin::Pending(_)) => metrics::record(Kind::QueueBlock, start),
                Ok(ipc::Begin::Complete(message)) => measure_receive(Ok(message), start),
                Err(error) => measure_receive(Err(error), start),
            }
            result
        })? {
            ipc::Begin::Complete(message) => Ok(message),
            ipc::Begin::Pending(task) => finish(task, wait_start).map(|message| message.unwrap()),
        }
    }
}

fn measure_send(result: Result<ipc::Delivery, Error>, start: Option<u32>) {
    let kind = match result {
        Ok(ipc::Delivery::Buffered) => Kind::QueueSend,
        Ok(ipc::Delivery::Handoff) => Kind::QueueHandoff,
        Err(Error::Full) => Kind::QueueFull,
        _ => return,
    };
    metrics::record(kind, start);
}

fn measure_receive(result: Result<Message, Error>, start: Option<u32>) {
    let kind = match result {
        Ok(_) => Kind::QueueReceive,
        Err(Error::Empty) => Kind::QueueEmpty,
        _ => return,
    };
    metrics::record(kind, start);
}

fn finish(task: TaskId, wait_start: Option<u32>) -> Result<Option<Message>, Error> {
    let result = update(|rt| rt.tasks.finish_ipc(task));
    if result == Err(Error::Timeout) {
        metrics::record(Kind::QueueTimeout, wait_start);
    }
    result
}

pub fn cancel(task: TaskId) -> Result<(), Error> {
    check_thread().map_err(|_| Error::InvalidContext)?;
    update(|rt| {
        let start = metrics::stamp();
        let result = rt.tasks.cancel_ipc(task);
        if result.is_ok() {
            metrics::record(Kind::QueueCancel, start);
        }
        result
    })
}

fn check_ipc_wait(timeout: Timeout) -> Result<(), Error> {
    check_unmasked().map_err(|_| Error::InvalidContext)?;
    check_wait(matches!(timeout, Timeout::NoWait | Timeout::Ticks(0)))
        .map_err(|_| Error::InvalidContext)
}

pub(super) fn check_wait(immediate: bool) -> Result<(), super::Error> {
    if !immediate && with(|rt| rt.timers.task.is_some() && rt.timers.task == rt.tasks.current()) {
        return Err(super::Error::Caller);
    }
    Ok(())
}

pub(super) struct Service {
    manager: timer::Manager,
    task: Option<TaskId>,
    waiting: bool,
    expires_at: [Option<u32>; timer::CAPACITY],
    wakes_at: Option<u32>,
}

impl Service {
    pub(super) const fn new() -> Self {
        Self {
            manager: timer::Manager::new(),
            task: None,
            waiting: false,
            expires_at: [None; timer::CAPACITY],
            wakes_at: None,
        }
    }
}

pub(super) fn tick(rt: &mut Runtime, now: u32) {
    let start = metrics::stamp();
    let tick = rt.timers.manager.tick(now);
    if tick.expirations > 0 {
        let kind = if tick.expirations == 1 {
            Kind::TimerExpire
        } else {
            Kind::TimerExpireMultiple
        };
        metrics::record(kind, start);
        let mut pending = tick.newly_pending;
        let at = metrics::stamp();
        while pending != 0 {
            let index = pending.trailing_zeros() as usize;
            rt.timers.expires_at[index] = at;
            pending &= pending - 1;
        }
    }
    if tick.ready && rt.timers.waiting {
        rt.timers.wakes_at = metrics::stamp();
        let task = rt.timers.task.unwrap();
        rt.tasks.wake(task).unwrap();
        rt.timers.waiting = false;
    }
}

pub fn install_service(
    storage: &'static mut [u32],
) -> Result<(), (super::Error, &'static mut [u32])> {
    if let Err(error) = check_unmasked() {
        return Err((error, storage));
    }
    if with(|rt| rt.boot != Boot::Fresh || rt.timers.task.is_some()) {
        return Err((super::Error::Started, storage));
    }
    let stack = Stack::new(storage).map_err(|storage| (super::Error::InvalidStack, storage))?;
    let ctx = Context::new(stack, service, super::exit, 0);
    update(|rt| {
        let id = rt
            .tasks
            .create("timer service", 0, ctx)
            .map_err(|(error, ctx)| {
                // SAFETY: Creation failed before the context was published.
                (error.into(), unsafe { ctx.stack.into_storage() })
            })?;
        rt.timers.task = Some(id);
        Ok(())
    })
}

extern "C" fn service(_: u32) {
    loop {
        let (claim, expired_at, wake_at) = update(|rt| {
            let claim = rt.timers.manager.claim();
            if claim.is_none() {
                rt.tasks.block_current(Wait::External).unwrap();
                rt.timers.waiting = true;
            }
            let expired_at = claim
                .as_ref()
                .and_then(|claim| rt.timers.expires_at[claim.id().slot()].take());
            (claim, expired_at, rt.timers.wakes_at.take())
        });
        if let Some(claim) = claim {
            metrics::record(Kind::TimerWake, wake_at);
            metrics::record(Kind::CallbackLatency, expired_at);
            let completed = claim.run();
            update(|rt| {
                rt.timers.manager.finish(completed).unwrap();
                rt.tasks.sleep_current(m2::ticks(), 1).unwrap();
            });
        }
    }
}

fn timer_transaction<R>(
    kind: Option<Kind>,
    operation: impl FnOnce(&mut timer::Manager, u32) -> Result<R, timer::Error>,
) -> Result<R, timer::Error> {
    check_thread().map_err(|_| timer::Error::InvalidContext)?;
    update(|rt| {
        if rt.timers.task.is_none() {
            return Err(timer::Error::InvalidContext);
        }
        let start = metrics::stamp();
        let result = operation(&mut rt.timers.manager, m2::ticks());
        if let Some(kind) = kind.filter(|_| result.is_ok()) {
            metrics::record(kind, start);
        }
        result
    })
}

pub fn create_timer(period: u32, mode: Mode, callback: Callback) -> Result<TimerId, timer::Error> {
    timer_transaction(None, |manager, _| manager.create(period, mode, callback))
}

pub fn start_timer(id: TimerId) -> Result<(), timer::Error> {
    timer_transaction(Some(Kind::TimerStart), |manager, now| {
        manager.start(id, now)
    })
}

pub fn restart_timer(id: TimerId) -> Result<(), timer::Error> {
    timer_transaction(Some(Kind::TimerRestart), |manager, now| {
        manager.restart(id, now)
    })
}

pub fn set_period(id: TimerId, period: u32) -> Result<(), timer::Error> {
    timer_transaction(None, |manager, now| manager.set_period(id, period, now))
}

pub fn stop_timer(id: TimerId) -> Result<(), timer::Error> {
    timer_transaction(Some(Kind::TimerStop), |manager, _| manager.stop(id))
}

pub fn destroy_timer(id: TimerId) -> Result<(), timer::Error> {
    timer_transaction(None, |manager, _| manager.destroy(id))
}

pub fn timer_active(id: TimerId) -> Result<bool, timer::Error> {
    timer_transaction(None, |manager, _| manager.is_active(id))
}

pub fn service_task() -> Option<TaskId> {
    with(|rt| rt.timers.task)
}

pub const IPC_BYTES: usize = super::Scheduler::<Context, { super::CAPACITY }>::ipc_storage_bytes();
pub const TIMER_BYTES: usize = size_of::<Service>();
