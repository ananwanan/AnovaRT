// SPDX-License-Identifier: Apache-2.0
//! Cortex-M3 synchronization API backed by the single scheduler runtime.

use super::{Boot, check_thread, check_unmasked, update, with};
use crate::scheduled::metrics::{self, Kind};
use anova_cortex_m::interrupt;
pub use anova_kernel::task::scheduler::sync::{Error, Match, Timeout};
use anova_kernel::task::{
    TaskId,
    scheduler::sync::{Begin, Config, Object, Request},
};
#[cfg(feature = "m10-shared-bus")]
use anova_kernel::time::Deadline;
use core::{
    cell::UnsafeCell,
    marker::PhantomData,
    ops::{Deref, DerefMut},
};

/// A static nonrecursive mutex and its protected data.
pub struct Mutex<T> {
    object: UnsafeCell<Option<Object>>,
    value: UnsafeCell<T>,
}

// SAFETY: The handle is published under PRIMASK. Only the owning task may
// reach the data through its non-transferable guard. T may move between tasks.
unsafe impl<T: Send> Sync for Mutex<T> {}

impl<T: Send> Mutex<T> {
    /// Construct a mutex. Its scheduler slot is reserved on first lock.
    pub const fn new(value: T) -> Self {
        Self {
            object: UnsafeCell::new(None),
            value: UnsafeCell::new(value),
        }
    }

    /// Wait until ownership is acquired.
    pub fn lock(&'static self) -> Result<MutexGuard<T>, Error> {
        self.lock_timeout(Timeout::Forever)
    }

    /// Attempt acquisition without blocking.
    pub fn try_lock(&'static self) -> Result<MutexGuard<T>, Error> {
        self.lock_timeout(Timeout::NoWait)
    }

    /// Acquire ownership within the supplied tick budget.
    pub fn lock_timeout(&'static self, timeout: Timeout) -> Result<MutexGuard<T>, Error> {
        self.acquire(timeout)
    }

    #[cfg(feature = "m10-shared-bus")]
    pub fn lock_until(&'static self, deadline: Deadline) -> Result<MutexGuard<T>, Error> {
        self.acquire(deadline)
    }

    fn acquire(&'static self, limit: impl Into<WaitLimit>) -> Result<MutexGuard<T>, Error> {
        let mut object = None;
        wait(limit, Request::Lock, Kind::MutexLock, |rt| {
            // SAFETY: wait runs this selector under PRIMASK without reentry.
            let stored = unsafe { &mut *self.object.get() };
            if stored.is_none() {
                *stored = Some(rt.tasks.register_sync(Config::Mutex)?);
            }
            object = *stored;
            Ok(stored.unwrap())
        })?;
        Ok(MutexGuard {
            mutex: self,
            object: object.unwrap(),
            task_local: PhantomData,
        })
    }
}

/// Exclusive access whose destructor releases ownership in the same task.
pub struct MutexGuard<T: Send + 'static> {
    mutex: &'static Mutex<T>,
    object: Object,
    task_local: PhantomData<*mut ()>,
}

impl<T: Send> Deref for MutexGuard<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: The scheduler assigned exclusive ownership to this guard.
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T: Send> DerefMut for MutexGuard<T> {
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: A mutable borrow of the unique guard excludes other borrows.
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T: Send> Drop for MutexGuard<T> {
    fn drop(&mut self) {
        check_thread().expect("mutex guard dropped outside Thread Mode");
        update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.unlock_sync(self.object);
            if let Ok(owner) = result {
                let kind = if owner.is_some() {
                    Kind::MutexHandoff
                } else {
                    Kind::MutexUnlock
                };
                metrics::record(kind, start);
            }
            result
        })
        .expect("mutex guard lost ownership");
    }
}

#[derive(Clone, Copy)]
enum WaitLimit {
    Relative(Timeout),
    #[cfg(feature = "m10-shared-bus")]
    Absolute(Deadline),
}

impl From<Timeout> for WaitLimit {
    fn from(timeout: Timeout) -> Self {
        Self::Relative(timeout)
    }
}

#[cfg(feature = "m10-shared-bus")]
impl From<Deadline> for WaitLimit {
    fn from(deadline: Deadline) -> Self {
        Self::Absolute(deadline)
    }
}

fn wait(
    limit: impl Into<WaitLimit>,
    request: Request,
    kind: Kind,
    object: impl FnOnce(&mut super::Runtime) -> Result<Object, Error>,
) -> Result<u32, Error> {
    check_unmasked().map_err(|_| Error::InvalidContext)?;
    let limit = limit.into();
    #[cfg(feature = "m7")]
    super::m7::check_wait(matches!(
        limit,
        WaitLimit::Relative(Timeout::NoWait | Timeout::Ticks(0))
    ))
    .map_err(|_| Error::InvalidContext)?;
    let started = update(|rt| {
        if rt.boot != Boot::Running || rt.tasks.current().is_none() {
            return Err(Error::InvalidContext);
        }
        let now = crate::m2::ticks();
        #[cfg(not(feature = "m10-shared-bus"))]
        let WaitLimit::Relative(timeout) = limit;
        #[cfg(feature = "m10-shared-bus")]
        let timeout = match limit {
            WaitLimit::Relative(timeout) => timeout,
            WaitLimit::Absolute(deadline) => match deadline.remaining(now) {
                0 => return Err(Error::Timeout),
                remaining => Timeout::Ticks(remaining),
            },
        };
        let object = object(rt)?;
        let start = metrics::stamp();
        let result = rt.tasks.begin_sync(object, request, timeout, now);
        let category = match result {
            Ok(Begin::Complete(_)) => Some(kind),
            Ok(Begin::Pending(_)) if request == Request::Lock => Some(Kind::MutexBlock),
            Ok(Begin::Pending(_)) => Some(Kind::SyncBlock),
            Err(_) => None,
        };
        if let Some(category) = category {
            metrics::record(category, start);
        }
        result
    })?;
    match started {
        Begin::Complete(bits) => Ok(bits),
        // M5 sets PendSV before restoring PRIMASK. Its architectural
        // barriers ensure the task continues here only after being readied.
        Begin::Pending(task) => update(|rt| rt.tasks.finish_sync(task)),
    }
}

/// A binary semaphore when max is one, otherwise a counting semaphore.
#[derive(Clone, Copy)]
pub struct Semaphore(Object);

impl Semaphore {
    /// Reserve a scheduler slot and initialize its count.
    pub fn new(initial: u32, max: u32) -> Result<Self, Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        update(|rt| rt.tasks.register_sync(Config::Semaphore { initial, max })).map(Self)
    }

    /// Consume a permit using the supplied tick budget.
    pub fn take(&self, timeout: Timeout) -> Result<(), Error> {
        wait(timeout, Request::Take, Kind::SemaphoreTake, |_| Ok(self.0)).map(|_| ())
    }

    /// Supply one permit from Thread Mode.
    pub fn give(&self) -> Result<(), Error> {
        self.notify(false)
    }

    /// Supply one permit from an ordinary configurable external IRQ.
    pub fn give_from_isr(&self) -> Result<(), Error> {
        self.notify(true)
    }

    fn notify(&self, isr: bool) -> Result<(), Error> {
        validate_notify(isr)?;
        update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.give_sync(self.0);
            metrics::record(
                if isr {
                    Kind::SemaphoreIrq
                } else {
                    Kind::SemaphoreGive
                },
                start,
            );
            result
        })
    }
}

/// A handle for a permanently resident group of 32 event bits.
#[derive(Clone, Copy)]
pub struct EventFlags(Object);

impl EventFlags {
    /// Reserve a scheduler slot with all flags clear.
    pub fn new() -> Result<Self, Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        update(|rt| rt.tasks.register_sync(Config::Event)).map(Self)
    }

    /// Wait for any bit in a nonzero mask.
    pub fn wait_any(&self, mask: u32, clear: bool, timeout: Timeout) -> Result<u32, Error> {
        self.wait_flags(mask, clear, timeout, Match::Any)
    }

    #[cfg(feature = "m10-shared-bus")]
    pub fn wait_any_until(&self, mask: u32, deadline: Deadline) -> Result<u32, Error> {
        self.wait_flags(mask, true, deadline, Match::Any)
    }

    /// Wait for all bits in a nonzero mask.
    pub fn wait_all(&self, mask: u32, clear: bool, timeout: Timeout) -> Result<u32, Error> {
        self.wait_flags(mask, clear, timeout, Match::All)
    }

    fn wait_flags(
        &self,
        mask: u32,
        clear: bool,
        limit: impl Into<WaitLimit>,
        mode: Match,
    ) -> Result<u32, Error> {
        wait(
            limit,
            Request::Flags { mask, mode, clear },
            Kind::EventWait,
            |_| Ok(self.0),
        )
    }

    /// Read the currently set bits in Thread Mode.
    pub fn get(&self) -> Result<u32, Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        update(|rt| rt.tasks.event_bits(self.0))
    }

    /// Clear the selected bits in Thread Mode.
    pub fn clear(&self, mask: u32) -> Result<(), Error> {
        check_thread().map_err(|_| Error::InvalidContext)?;
        update(|rt| rt.tasks.clear_sync(self.0, mask))
    }

    /// Publish bits from Thread Mode.
    pub fn set(&self, mask: u32) -> Result<(), Error> {
        self.notify(mask, false)
    }

    /// Publish bits from an ordinary configurable external IRQ.
    pub fn set_from_isr(&self, mask: u32) -> Result<(), Error> {
        self.notify(mask, true)
    }

    fn notify(&self, mask: u32, isr: bool) -> Result<(), Error> {
        validate_notify(isr)?;
        update(|rt| {
            let start = metrics::stamp();
            let result = rt.tasks.set_sync(self.0, mask);
            metrics::record(if isr { Kind::EventIrq } else { Kind::EventSet }, start);
            result
        })
    }
}

fn validate_notify(isr: bool) -> Result<(), Error> {
    match (isr, interrupt::exception_number()) {
        (true, 16..) | (false, 0) => Ok(()),
        _ => Err(Error::InvalidContext),
    }
}

/// Check whether the running task can exit without abandoning a grant or lock.
pub fn check_exit() -> Result<(), Error> {
    check_thread().map_err(|_| Error::InvalidContext)?;
    with(|rt| rt.tasks.check_sync_exit())
}

/// Cancel an uncommitted wait owned by the supplied task generation.
pub fn cancel(task: TaskId) -> Result<(), Error> {
    check_thread().map_err(|_| Error::InvalidContext)?;
    update(|rt| rt.tasks.cancel_sync(task))
}
