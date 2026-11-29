// SPDX-License-Identifier: Apache-2.0
//! Fixed-size, by-value messages on the shared synchronization wait queue.

use super::{Completion, Entry, Object, Request, Timeout};
use crate::task::{
    TaskId,
    scheduler::{Action, MAX_SLEEP, Scheduler},
};

pub const MAX_QUEUES: usize = 8;
pub const MAX_DEPTH: usize = 16;
pub const BUFFERED_MESSAGES: usize = 48;
pub const MESSAGE_BYTES: usize = 32;
pub type Message = [u8; MESSAGE_BYTES];

/// Permanent queue handle. Use it with the scheduler that issued it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Queue(Object);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Full,
    Empty,
    Timeout,
    Cancelled,
    InvalidCapacity,
    InvalidTimeout,
    InvalidContext,
    InvalidHandle,
    InvalidTask,
    CapacityExceeded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delivery {
    Buffered,
    Handoff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begin<T> {
    Complete(T),
    Pending(TaskId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueStatus {
    pub len: u8,
    pub capacity: u8,
}

impl QueueStatus {
    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    pub fn is_full(self) -> bool {
        self.len == self.capacity
    }
}

#[derive(Clone, Copy)]
struct Ring {
    start: u8,
    head: u8,
    status: QueueStatus,
}

impl Ring {
    const EMPTY: Self = Self {
        start: 0,
        head: 0,
        status: QueueStatus {
            len: 0,
            capacity: 0,
        },
    };

    fn push(&mut self, data: &mut [Message; BUFFERED_MESSAGES], message: Message) {
        debug_assert!(!self.status.is_full());
        let tail = (self.head + self.status.len) % self.status.capacity;
        data[usize::from(self.start + tail)] = message;
        self.status.len += 1;
    }

    fn pop(&mut self, data: &[Message; BUFFERED_MESSAGES]) -> Message {
        debug_assert!(!self.status.is_empty());
        let message = data[usize::from(self.start + self.head)];
        self.head = (self.head + 1) % self.status.capacity;
        self.status.len -= 1;
        message
    }
}

pub(super) struct Queues<const N: usize> {
    rings: [Ring; MAX_QUEUES],
    data: [Message; BUFFERED_MESSAGES],
    used: u8,
    pub(super) sending: [Option<Message>; N],
}

impl<const N: usize> Queues<N> {
    pub(super) const fn new() -> Self {
        Self {
            rings: [Ring::EMPTY; MAX_QUEUES],
            data: [[0; MESSAGE_BYTES]; BUFFERED_MESSAGES],
            used: 0,
            sending: [None; N],
        }
    }
}

impl<T, const N: usize> Scheduler<T, N> {
    pub const fn ipc_storage_bytes() -> usize {
        size_of::<Queues<N>>()
    }

    pub fn register_queue(&mut self, capacity: usize) -> Result<Queue, Error> {
        if !(1..=MAX_DEPTH).contains(&capacity) {
            return Err(Error::InvalidCapacity);
        }
        let slot = self
            .sync
            .ipc
            .rings
            .iter()
            .position(|ring| ring.status.capacity == 0)
            .ok_or(Error::CapacityExceeded)?;
        let index = self
            .sync
            .objects
            .iter()
            .position(|entry| matches!(entry, Entry::Empty))
            .ok_or(Error::CapacityExceeded)?;
        let ipc = &mut self.sync.ipc;
        if usize::from(ipc.used) + capacity > BUFFERED_MESSAGES {
            return Err(Error::CapacityExceeded);
        }
        ipc.rings[slot].start = ipc.used;
        ipc.rings[slot].status.capacity = capacity as u8;
        ipc.used += capacity as u8;
        self.sync.objects[index] = Entry::Queue(slot as u8);
        Ok(Queue(Object(index as u8)))
    }

    fn ring_index(&self, queue: Queue) -> Result<usize, Error> {
        match self.sync.objects[usize::from(queue.0.0)] {
            Entry::Queue(slot) => Ok(usize::from(slot)),
            _ => Err(Error::InvalidHandle),
        }
    }

    pub fn queue_status(&self, queue: Queue) -> Result<QueueStatus, Error> {
        Ok(self.sync.ipc.rings[self.ring_index(queue)?].status)
    }

    /// Immediate serialized operation usable by a trusted ISR adapter.
    pub fn try_send(&mut self, queue: Queue, message: Message) -> Result<Delivery, Error> {
        let index = self.ring_index(queue)?;
        if let Some(wait) = self.best(queue.0, |request| request == Request::IpcReceive) {
            self.publish(wait, Completion::Ipc(Ok(Some(message))));
            Ok(Delivery::Handoff)
        } else {
            let ring = &mut self.sync.ipc.rings[index];
            if ring.status.is_full() {
                return Err(Error::Full);
            }
            ring.push(&mut self.sync.ipc.data, message);
            Ok(Delivery::Buffered)
        }
    }

    pub fn try_receive(&mut self, queue: Queue) -> Result<Message, Error> {
        let index = self.ring_index(queue)?;
        let ring = &mut self.sync.ipc.rings[index];
        if ring.status.is_empty() {
            return Err(Error::Empty);
        }
        let message = ring.pop(&self.sync.ipc.data);
        if let Some(wait) = self.best(queue.0, |request| request == Request::IpcSend) {
            let pending = self.sync.ipc.sending[wait.task.slot].take().unwrap();
            self.sync.ipc.rings[index].push(&mut self.sync.ipc.data, pending);
            self.publish(wait, Completion::Ipc(Ok(None)));
        }
        Ok(message)
    }

    pub fn begin_send(
        &mut self,
        queue: Queue,
        message: Message,
        timeout: Timeout,
        now: u32,
    ) -> Result<Begin<Delivery>, Error> {
        let (task, deadline) = self.ipc_caller(timeout, now)?;
        match self.try_send(queue, message) {
            Err(Error::Full) if !matches!(timeout, Timeout::NoWait | Timeout::Ticks(0)) => {
                self.register_wait(task, queue.0, Request::IpcSend, deadline)
                    .map_err(|_| Error::InvalidTask)?;
                self.sync.ipc.sending[task.slot] = Some(message);
                Ok(Begin::Pending(task))
            }
            result => result.map(Begin::Complete),
        }
    }

    pub fn begin_receive(
        &mut self,
        queue: Queue,
        timeout: Timeout,
        now: u32,
    ) -> Result<Begin<Message>, Error> {
        let (task, deadline) = self.ipc_caller(timeout, now)?;
        match self.try_receive(queue) {
            Err(Error::Empty) if !matches!(timeout, Timeout::NoWait | Timeout::Ticks(0)) => {
                self.register_wait(task, queue.0, Request::IpcReceive, deadline)
                    .map_err(|_| Error::InvalidTask)?;
                Ok(Begin::Pending(task))
            }
            result => result.map(Begin::Complete),
        }
    }

    fn ipc_caller(&self, timeout: Timeout, now: u32) -> Result<(TaskId, Option<u32>), Error> {
        let deadline = match timeout {
            Timeout::Ticks(n) if n > MAX_SLEEP => return Err(Error::InvalidTimeout),
            Timeout::Ticks(n) if n != 0 => Some(now.wrapping_add(n)),
            _ => None,
        };
        let task = self.current().ok_or(Error::InvalidContext)?;
        if !matches!(self.action, Action::Keep | Action::Rotate) || self.has_sync_result(task) {
            return Err(Error::InvalidTask);
        }
        Ok((task, deadline))
    }

    /// Collect once. A send completion has no payload.
    pub fn finish_ipc(&mut self, task: TaskId) -> Result<Option<Message>, Error> {
        if self.current() != Some(task) {
            return Err(Error::InvalidTask);
        }
        match self.sync.results[task.slot] {
            Some(Completion::Ipc(result)) => {
                self.sync.results[task.slot] = None;
                result
            }
            _ => Err(Error::InvalidTask),
        }
    }

    pub fn cancel_ipc(&mut self, task: TaskId) -> Result<(), Error> {
        self.get(task).map_err(|_| Error::InvalidTask)?;
        let wait = self.sync.waits[task.slot].ok_or(Error::InvalidTask)?;
        if !matches!(wait.request, Request::IpcSend | Request::IpcReceive) {
            return Err(Error::InvalidTask);
        }
        self.complete(wait, Err(super::Error::Cancelled));
        Ok(())
    }

    pub(super) fn ipc_consistent(&self) -> bool {
        let mut end = 0;
        self.sync.ipc.rings.iter().all(|ring| {
            if ring.status.capacity == 0 {
                return ring.status.len == 0;
            }
            if ring.start != end {
                return false;
            }
            end += ring.status.capacity;
            ring.status.len <= ring.status.capacity
                && (ring.status.capacity == 0 || ring.head < ring.status.capacity)
        }) && end == self.sync.ipc.used
            && usize::from(end) <= BUFFERED_MESSAGES
            && self.sync.waits.iter().enumerate().all(|(slot, pending)| {
                self.sync.ipc.sending[slot].is_some()
                    == pending.is_some_and(|wait| wait.request == Request::IpcSend)
                    && pending.is_none_or(|wait| match wait.request {
                        Request::IpcSend => self
                            .queue_status(Queue(wait.object))
                            .is_ok_and(QueueStatus::is_full),
                        Request::IpcReceive => self
                            .queue_status(Queue(wait.object))
                            .is_ok_and(QueueStatus::is_empty),
                        _ => true,
                    })
            })
    }
}

#[cfg(test)]
mod tests;
