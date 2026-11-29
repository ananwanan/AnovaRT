// SPDX-License-Identifier: Apache-2.0
//! Bounded synchronization transactions. The runtime must serialize all calls
//! with tick and dispatch and resume a pending caller before collecting it.

#[cfg(feature = "ipc-timers")]
pub mod ipc;

use super::{IDLE_PRIORITY, NONE, Scheduler, State, TaskId, Wait, reached};

/// Maximum synchronization objects per scheduler. Objects live until reset.
pub const OBJECT_CAPACITY: usize = 16;

/// Handle issued by one scheduler. Use it only with the issuing scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Object(u8);

/// Maximum wait in delivered ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timeout {
    /// Attempt once.
    NoWait,
    /// Wait for notification or cancellation.
    Forever,
    /// Wait at most this many delivered ticks. Zero is an immediate attempt.
    Ticks(u32),
}

/// Synchronization transaction failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The condition was false during an immediate attempt.
    WouldBlock,
    /// The deadline won the race.
    Timeout,
    /// The caller is outside a supported execution context.
    InvalidContext,
    /// Invalid object, parameters or timeout.
    InvalidArgument,
    /// Invalid task generation or state.
    InvalidTask,
    /// The static object registry is full.
    CapacityExceeded,
    /// Recursive locking or cyclic mutex dependency.
    Deadlock,
    /// Unlock attempted by a different task.
    NotOwner,
    /// The semaphore is full.
    Overflow,
    /// A task still owns a mutex or has a result to consume.
    OwnerExited,
    /// Another task cancelled the pending wait.
    Cancelled,
}

/// Event matching predicate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// At least one requested bit is present.
    Any,
    /// All requested bits are present.
    All,
}

/// Object configuration at registration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Config {
    /// Nonrecursive priority-inheriting mutex.
    Mutex,
    /// Binary or counting semaphore.
    Semaphore {
        /// Available permits at creation.
        initial: u32,
        /// Maximum available permits.
        max: u32,
    },
    /// Initially clear 32-bit event flags.
    Event,
}

/// Wait operation and matching options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Acquire a mutex.
    Lock,
    /// Consume a semaphore permit.
    Take,
    #[cfg(feature = "ipc-timers")]
    #[doc(hidden)]
    IpcSend,
    #[cfg(feature = "ipc-timers")]
    #[doc(hidden)]
    IpcReceive,
    /// Wait for matching event bits.
    Flags {
        /// Nonzero mask.
        mask: u32,
        /// Matching predicate.
        mode: Match,
        /// Clear the matched bits when granting.
        clear: bool,
    },
}

impl Request {
    fn matches(self, bits: u32) -> Option<(u32, bool)> {
        if let Self::Flags { mask, mode, clear } = self {
            let matched = mask & bits;
            if matched != 0 && (mode == Match::Any || matched == mask) {
                return Some((matched, clear));
            }
        }
        None
    }
}

/// Outcome of beginning a wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin {
    /// Immediate acquisition. Event operations return the matched bits.
    Complete(u32),
    /// Registered a wait. Collect its result after resuming.
    Pending(TaskId),
}

#[derive(Clone, Copy)]
enum Entry {
    Empty,
    Mutex(Option<TaskId>),
    Semaphore {
        count: u32,
        max: u32,
    },
    Event(u32),
    #[cfg(feature = "ipc-timers")]
    Queue(u8),
}

#[derive(Clone, Copy)]
pub(super) struct Pending {
    task: TaskId,
    object: Object,
    request: Request,
    deadline: Option<u32>,
}

#[cfg(not(feature = "ipc-timers"))]
type Completion = Result<u32, Error>;

#[cfg(feature = "ipc-timers")]
#[derive(Clone, Copy)]
enum Completion {
    Sync(Result<u32, Error>),
    #[cfg(feature = "ipc-timers")]
    Ipc(Result<Option<ipc::Message>, ipc::Error>),
}

pub(super) struct StateData<const N: usize> {
    pub(super) base: [u8; N],
    pub(super) waits: [Option<Pending>; N],
    results: [Option<Completion>; N],
    order: [u8; N],
    length: usize,
    objects: [Entry; OBJECT_CAPACITY],
    #[cfg(feature = "ipc-timers")]
    ipc: ipc::Queues<N>,
}

impl<const N: usize> StateData<N> {
    pub(super) const fn new() -> Self {
        Self {
            base: [IDLE_PRIORITY; N],
            waits: [None; N],
            results: [None; N],
            order: [NONE; N],
            length: 0,
            objects: [Entry::Empty; OBJECT_CAPACITY],
            #[cfg(feature = "ipc-timers")]
            ipc: ipc::Queues::new(),
        }
    }
}

impl<T, const N: usize> Scheduler<T, N> {
    /// Sizes of a waiter slot, ordered FIFO and registry entry in bytes.
    pub const fn sync_layout() -> [usize; 3] {
        [
            size_of::<Option<Pending>>() + size_of::<Option<Completion>>(),
            size_of::<[u8; N]>() + size_of::<usize>(),
            size_of::<Entry>(),
        ]
    }

    /// Register a permanently resident synchronization object.
    pub fn register_sync(&mut self, config: Config) -> Result<Object, Error> {
        let entry = match config {
            Config::Mutex => Entry::Mutex(None),
            Config::Semaphore { initial, max } if max != 0 && initial <= max => Entry::Semaphore {
                count: initial,
                max,
            },
            Config::Semaphore { .. } => return Err(Error::InvalidArgument),
            Config::Event => Entry::Event(0),
        };
        let (slot, object) = self
            .sync
            .objects
            .iter_mut()
            .enumerate()
            .find(|(_, entry)| matches!(entry, Entry::Empty))
            .ok_or(Error::CapacityExceeded)?;
        *object = entry;
        Ok(Object(slot as u8))
    }

    /// Return the priority configured at task creation.
    pub fn base_priority(&self, task: TaskId) -> Result<u8, Error> {
        self.get(task).map_err(|_| Error::InvalidTask)?;
        Ok(self.sync.base[task.slot])
    }

    /// Verify that normal task exit can leave synchronization state intact.
    pub fn check_sync_exit(&self) -> Result<(), Error> {
        let task = self.current().ok_or(Error::InvalidContext)?;
        if self.can_exit(task) {
            Ok(())
        } else {
            Err(Error::OwnerExited)
        }
    }

    pub(super) fn has_sync_result(&self, task: TaskId) -> bool {
        self.sync.results[task.slot].is_some()
    }

    pub(super) fn can_exit(&self, task: TaskId) -> bool {
        self.sync.waits[task.slot].is_none()
            && self.sync.results[task.slot].is_none()
            && !self
                .sync
                .objects
                .iter()
                .any(|entry| matches!(entry, Entry::Mutex(Some(owner)) if *owner == task))
    }

    /// Attempt the operation and atomically register a wait if needed.
    pub fn begin_sync(
        &mut self,
        object: Object,
        request: Request,
        timeout: Timeout,
        now: u32,
    ) -> Result<Begin, Error> {
        let deadline = match timeout {
            Timeout::Ticks(n) if n > super::MAX_SLEEP => return Err(Error::InvalidArgument),
            Timeout::Ticks(n) if n != 0 => Some(now.wrapping_add(n)),
            _ => None,
        };
        let task = self.current().ok_or(Error::InvalidContext)?;
        if !matches!(self.action, super::Action::Keep | super::Action::Rotate)
            || self.sync.results[task.slot].is_some()
        {
            return Err(Error::InvalidTask);
        }
        let entry = &mut self.sync.objects[usize::from(object.0)];
        match (*entry, request) {
            (Entry::Mutex(None), Request::Lock) => {
                *entry = Entry::Mutex(Some(task));
                return Ok(Begin::Complete(0));
            }
            (Entry::Mutex(Some(owner)), Request::Lock) if owner == task => {
                return Err(Error::Deadlock);
            }
            (Entry::Mutex(Some(_)), Request::Lock) => {}
            (Entry::Semaphore { count, max }, Request::Take) if count != 0 => {
                *entry = Entry::Semaphore {
                    count: count - 1,
                    max,
                };
                return Ok(Begin::Complete(0));
            }
            (Entry::Semaphore { .. }, Request::Take) => {}
            (Entry::Event(bits), Request::Flags { mask, .. }) if mask != 0 => {
                if let Some((matched, clear)) = request.matches(bits) {
                    if clear {
                        *entry = Entry::Event(bits & !matched);
                    }
                    return Ok(Begin::Complete(matched));
                }
            }
            _ => return Err(Error::InvalidArgument),
        }
        if matches!(timeout, Timeout::NoWait | Timeout::Ticks(0)) {
            return Err(Error::WouldBlock);
        }
        if request == Request::Lock {
            let mut owner = self.owner(object);
            for _ in 0..N {
                let Some(id) = owner else { break };
                if id == task {
                    return Err(Error::Deadlock);
                }
                owner = self.donation_target(id.slot);
            }
        }
        self.register_wait(task, object, request, deadline)?;
        if request == Request::Lock {
            self.recompute_priorities();
        }
        Ok(Begin::Pending(task))
    }

    fn register_wait(
        &mut self,
        task: TaskId,
        object: Object,
        request: Request,
        deadline: Option<u32>,
    ) -> Result<(), Error> {
        if self.sync.length == N {
            return Err(Error::CapacityExceeded);
        }
        self.block_current(Wait::External)
            .map_err(|_| Error::InvalidTask)?;
        self.sync.waits[task.slot] = Some(Pending {
            task,
            object,
            request,
            deadline,
        });
        self.sync.order[self.sync.length] = task.slot as u8;
        self.sync.length += 1;
        Ok(())
    }

    /// Consume a committed result once, from the original running task.
    pub fn finish_sync(&mut self, task: TaskId) -> Result<u32, Error> {
        if self.current() != Some(task) {
            return Err(Error::InvalidTask);
        }
        #[cfg(not(feature = "ipc-timers"))]
        return self.sync.results[task.slot]
            .take()
            .ok_or(Error::InvalidTask)?;
        #[cfg(feature = "ipc-timers")]
        match self.sync.results[task.slot] {
            Some(Completion::Sync(result)) => {
                self.sync.results[task.slot] = None;
                result
            }
            _ => Err(Error::InvalidTask),
        }
    }

    /// Cancel a still-pending wait. A committed grant is irrevocable.
    pub fn cancel_sync(&mut self, task: TaskId) -> Result<(), Error> {
        self.get(task).map_err(|_| Error::InvalidTask)?;
        let wait = self.sync.waits[task.slot].ok_or(Error::InvalidTask)?;
        #[cfg(feature = "ipc-timers")]
        if matches!(wait.request, Request::IpcSend | Request::IpcReceive) {
            return Err(Error::InvalidTask);
        }
        self.complete(wait, Err(Error::Cancelled));
        if wait.request == Request::Lock {
            self.recompute_priorities();
        }
        Ok(())
    }

    fn best(&self, object: Object, accepts: impl Fn(Request) -> bool) -> Option<Pending> {
        self.sync.order[..self.sync.length]
            .iter()
            .filter_map(|&slot| self.sync.waits[usize::from(slot)])
            .filter(|wait| wait.object == object && accepts(wait.request))
            .min_by_key(|wait| self.metadata[wait.task.slot].priority)
    }

    fn complete(&mut self, wait: Pending, result: Result<u32, Error>) {
        #[cfg(feature = "ipc-timers")]
        if matches!(wait.request, Request::IpcSend | Request::IpcReceive) {
            let error = match result {
                Err(Error::Timeout) => ipc::Error::Timeout,
                Err(Error::Cancelled) => ipc::Error::Cancelled,
                _ => unreachable!(),
            };
            self.sync.ipc.sending[wait.task.slot] = None;
            self.publish(wait, Completion::Ipc(Err(error)));
            return;
        }
        #[cfg(feature = "ipc-timers")]
        self.publish(wait, Completion::Sync(result));
        #[cfg(not(feature = "ipc-timers"))]
        self.publish(wait, result);
    }

    fn publish(&mut self, wait: Pending, result: Completion) {
        let slot = wait.task.slot;
        let position = self.sync.order[..self.sync.length]
            .iter()
            .position(|&queued| usize::from(queued) == slot)
            .unwrap();
        self.sync
            .order
            .copy_within(position + 1..self.sync.length, position);
        self.sync.length -= 1;
        self.sync.order[self.sync.length] = NONE;
        self.sync.waits[slot] = None;
        self.sync.results[slot] = Some(result);
        self.wake_task(wait.task).unwrap();
    }

    pub(super) fn expire_sync(&mut self, now: u32) {
        let mut donation_changed = false;
        let mut index = 0;
        while index < self.sync.length {
            let wait = self.sync.waits[usize::from(self.sync.order[index])].unwrap();
            if wait.deadline.is_some_and(|deadline| reached(now, deadline)) {
                self.complete(wait, Err(Error::Timeout));
                donation_changed |= wait.request == Request::Lock;
            } else {
                index += 1;
            }
        }
        if donation_changed {
            self.recompute_priorities();
        }
    }

    fn owner(&self, object: Object) -> Option<TaskId> {
        match self.sync.objects[usize::from(object.0)] {
            Entry::Mutex(owner) => owner,
            _ => None,
        }
    }

    /// Unlock as the current owner, returning the new owner after a handoff.
    pub fn unlock_sync(&mut self, object: Object) -> Result<Option<TaskId>, Error> {
        let task = self.current().ok_or(Error::InvalidContext)?;
        if !matches!(self.sync.objects[usize::from(object.0)], Entry::Mutex(_)) {
            return Err(Error::InvalidArgument);
        }
        if self.owner(object) != Some(task) {
            return Err(Error::NotOwner);
        }
        let next = self.best(object, |_| true);
        self.sync.objects[usize::from(object.0)] = Entry::Mutex(next.map(|wait| wait.task));
        if let Some(wait) = next {
            self.complete(wait, Ok(0));
            self.recompute_priorities();
        }
        Ok(next.map(|wait| wait.task))
    }

    /// Grant one permit or increment the available count.
    pub fn give_sync(&mut self, object: Object) -> Result<(), Error> {
        let Entry::Semaphore { count, max } = self.sync.objects[usize::from(object.0)] else {
            return Err(Error::InvalidArgument);
        };
        if let Some(wait) = self.best(object, |_| true) {
            self.complete(wait, Ok(0));
        } else if count == max {
            return Err(Error::Overflow);
        } else {
            self.sync.objects[usize::from(object.0)] = Entry::Semaphore {
                count: count + 1,
                max,
            };
        }
        Ok(())
    }

    /// Read the current event bits.
    pub fn event_bits(&self, object: Object) -> Result<u32, Error> {
        match self.sync.objects[usize::from(object.0)] {
            Entry::Event(bits) => Ok(bits),
            _ => Err(Error::InvalidArgument),
        }
    }

    /// Clear bits without changing latched results.
    pub fn clear_sync(&mut self, object: Object, mask: u32) -> Result<(), Error> {
        let bits = self.event_bits(object)?;
        self.sync.objects[usize::from(object.0)] = Entry::Event(bits & !mask);
        Ok(())
    }

    /// Set bits and complete matches in effective priority and FIFO order.
    pub fn set_sync(&mut self, object: Object, mask: u32) -> Result<(), Error> {
        let mut bits = self.event_bits(object)? | mask;
        while let Some(wait) = self.best(object, |request| request.matches(bits).is_some()) {
            let (matched, clear) = wait.request.matches(bits).unwrap();
            if clear {
                bits &= !matched;
            }
            self.complete(wait, Ok(matched));
        }
        self.sync.objects[usize::from(object.0)] = Entry::Event(bits);
        Ok(())
    }

    fn donation_target(&self, slot: usize) -> Option<TaskId> {
        let wait = self.sync.waits[slot]?;
        if wait.request == Request::Lock {
            self.owner(wait.object)
        } else {
            None
        }
    }

    pub(super) fn sync_consistent(&self) -> bool {
        let mut seen = [false; N];
        for &slot in &self.sync.order[..self.sync.length] {
            let slot = usize::from(slot);
            let Some(wait) = self.sync.waits[slot] else {
                return false;
            };
            let pending_current = self.current() == Some(wait.task)
                && matches!(self.action, super::Action::Block(Wait::External));
            if seen[slot]
                || wait.task.slot != slot
                || self.sync.results[slot].is_some()
                || !self
                    .get(wait.task)
                    .is_ok_and(|task| pending_current || task.state() == State::Blocked)
            {
                return false;
            }
            seen[slot] = true;
        }
        for (slot, queued) in seen.into_iter().enumerate() {
            if queued != self.sync.waits[slot].is_some() {
                return false;
            }
            if self.sync.results[slot].is_some()
                && !self
                    .get(self.id(slot))
                    .is_ok_and(|t| matches!(t.state(), State::Ready | State::Running))
            {
                return false;
            }
            let expected = (0..N)
                .filter(|&other| self.donation_target(other) == Some(self.id(slot)))
                .map(|other| self.metadata[other].priority)
                .fold(self.sync.base[slot], u8::min);
            if self.metadata[slot].priority != expected {
                return false;
            }
        }
        #[cfg(feature = "ipc-timers")]
        if !self.ipc_consistent() {
            return false;
        }
        self.sync.objects.iter().all(|entry| match *entry {
            Entry::Mutex(Some(owner)) => self
                .get(owner)
                .is_ok_and(|task| task.state() != State::Terminated),
            Entry::Semaphore { count, max } => count <= max,
            _ => true,
        })
    }

    fn recompute_priorities(&mut self) {
        let mut priorities = self.sync.base;
        for _ in 0..N {
            let mut changed = false;
            for slot in 0..N {
                if let Some(owner) = self.donation_target(slot)
                    && priorities[slot] < priorities[owner.slot]
                {
                    priorities[owner.slot] = priorities[slot];
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        // Walk each original FIFO in order. Migrants append to the destination
        // after its existing entries, preserving order within a source FIFO.
        let originals = self.queues;
        for (priority, queue) in originals.into_iter().enumerate() {
            let mut slot = queue.head;
            while slot != NONE {
                let index = usize::from(slot);
                let next = self.metadata[index].link;
                if usize::from(priorities[index]) != priority {
                    self.move_ready(index, priorities[index]);
                }
                if slot == queue.tail {
                    break;
                }
                slot = next;
            }
        }
        for (slot, priority) in priorities.into_iter().enumerate() {
            self.metadata[slot].priority = priority;
        }
    }

    fn move_ready(&mut self, slot: usize, priority: u8) {
        let old = usize::from(self.metadata[slot].priority);
        let mut previous = NONE;
        let mut cursor = self.queues[old].head;
        for _ in 0..N {
            if usize::from(cursor) == slot {
                break;
            }
            previous = cursor;
            cursor = self.metadata[usize::from(cursor)].link;
        }
        let next = core::mem::replace(&mut self.metadata[slot].link, NONE);
        let queue = &mut self.queues[old];
        if previous == NONE {
            queue.head = next;
        } else {
            self.metadata[usize::from(previous)].link = next;
        }
        if queue.tail == cursor {
            queue.tail = previous;
        }
        if queue.head == NONE {
            self.ready &= !(1 << old);
        }
        self.metadata[slot].priority = priority;
        self.enqueue(slot);
    }
}

#[cfg(test)]
mod tests;
