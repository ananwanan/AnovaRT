// SPDX-License-Identifier: Apache-2.0
//! Fixed-priority single-core policy. The caller serializes transactions.

#[cfg(feature = "synchronization")]
pub mod sync;

use super::{Error, State, Table, Task, TaskId};

pub const IDLE_PRIORITY: u8 = 31;
pub const QUANTUM: u8 = 5;
pub const MAX_SLEEP: u32 = i32::MAX as u32;
const NONE: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
    External,
    Until(u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Keep,
    Rotate,
    Block(Wait),
    Exit,
}

#[derive(Clone, Copy)]
struct Meta {
    priority: u8,
    remaining: u8,
    link: u8,
    wait: Option<Wait>,
}

impl Meta {
    const EMPTY: Self = Self {
        priority: IDLE_PRIORITY,
        remaining: QUANTUM,
        link: NONE,
        wait: None,
    };
}

#[derive(Clone, Copy)]
struct Queue {
    head: u8,
    tail: u8,
}

pub struct Scheduler<T, const N: usize = 8> {
    table: Table<T, N>,
    metadata: [Meta; N],
    queues: [Queue; IDLE_PRIORITY as usize],
    ready: u32,
    action: Action,
    #[cfg(feature = "synchronization")]
    sync: sync::StateData<N>,
}

impl<T, const N: usize> Default for Scheduler<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> Scheduler<T, N> {
    pub const fn new() -> Self {
        assert!(N <= NONE as usize);
        Self {
            table: Table::new(),
            metadata: [Meta::EMPTY; N],
            queues: [Queue {
                head: NONE,
                tail: NONE,
            }; IDLE_PRIORITY as usize],
            ready: 0,
            action: Action::Keep,
            #[cfg(feature = "synchronization")]
            sync: sync::StateData::new(),
        }
    }

    pub fn create(
        &mut self,
        name: &'static str,
        priority: u8,
        context: T,
    ) -> Result<TaskId, (Error, T)> {
        if priority >= IDLE_PRIORITY {
            return Err((Error::InvalidState, context));
        }
        let id = self.table.create(name, context)?;
        self.metadata[id.slot].priority = priority;
        #[cfg(feature = "synchronization")]
        {
            self.sync.base[id.slot] = priority;
        }
        self.enqueue(id.slot);
        Ok(id)
    }

    pub fn current(&self) -> Option<TaskId> {
        self.table.current()
    }

    pub fn get(&self, id: TaskId) -> Result<&Task<T>, Error> {
        self.table.get(id)
    }

    pub fn context_mut(&mut self, id: TaskId) -> Result<&mut T, Error> {
        self.table.context_mut(id)
    }

    pub fn priority(&self, id: TaskId) -> Result<u8, Error> {
        self.get(id)?;
        Ok(self.metadata[id.slot].priority)
    }

    pub fn reap(&mut self, id: TaskId) -> Result<T, Error> {
        let context = self.table.reap(id)?;
        self.metadata[id.slot] = Meta::EMPTY;
        #[cfg(feature = "synchronization")]
        {
            self.sync.base[id.slot] = IDLE_PRIORITY;
        }
        Ok(context)
    }

    fn enqueue(&mut self, slot: usize) {
        let priority = self.metadata[slot].priority;
        let queue = &mut self.queues[usize::from(priority)];
        debug_assert_eq!(self.metadata[slot].link, NONE);
        if queue.tail == NONE {
            queue.head = slot as u8;
        } else {
            self.metadata[usize::from(queue.tail)].link = slot as u8;
        }
        queue.tail = slot as u8;
        self.ready |= 1 << priority;
    }

    fn pop(&mut self) -> Option<TaskId> {
        if self.ready == 0 {
            return None;
        }
        let priority = self.ready.trailing_zeros() as usize;
        let queue = &mut self.queues[priority];
        let slot = usize::from(queue.head);
        queue.head = core::mem::replace(&mut self.metadata[slot].link, NONE);
        if queue.head == NONE {
            queue.tail = NONE;
            self.ready &= !(1 << priority);
        }
        Some(self.id(slot))
    }

    fn id(&self, slot: usize) -> TaskId {
        TaskId {
            slot,
            generation: self.table.slots[slot].generation,
        }
    }

    fn set_state(&mut self, slot: usize, state: State) {
        self.table.slots[slot].task.as_mut().unwrap().state = state;
    }

    pub fn needs_dispatch(&self) -> bool {
        match self.current() {
            None => self.ready != 0,
            Some(id) => {
                let priority = u32::from(self.metadata[id.slot].priority);
                let best = self.ready.trailing_zeros();
                match self.action {
                    Action::Block(_) | Action::Exit => true,
                    Action::Rotate => best <= priority,
                    Action::Keep => best < priority,
                }
            }
        }
    }

    pub fn yield_current(&mut self) -> Result<(), Error> {
        let id = self.current().ok_or(Error::InvalidState)?;
        if !matches!(self.action, Action::Keep | Action::Rotate) {
            return Err(Error::InvalidState);
        }
        self.metadata[id.slot].remaining = QUANTUM;
        self.action = Action::Rotate;
        Ok(())
    }

    pub fn block_current(&mut self, wait: Wait) -> Result<(), Error> {
        self.request(Action::Block(wait))
    }

    pub fn sleep_current(&mut self, now: u32, delay: u32) -> Result<(), Error> {
        match delay {
            0 => self.yield_current(),
            1..=MAX_SLEEP => self.block_current(Wait::Until(now.wrapping_add(delay))),
            _ => Err(Error::InvalidState),
        }
    }

    pub fn exit_current(&mut self) -> Result<(), Error> {
        #[cfg(feature = "synchronization")]
        if self.current().is_some_and(|id| !self.can_exit(id)) {
            return Err(Error::InvalidState);
        }
        self.request(Action::Exit)
    }

    fn request(&mut self, action: Action) -> Result<(), Error> {
        let current = self.current();
        #[cfg(feature = "synchronization")]
        if current.is_some_and(|task| self.has_sync_result(task)) {
            return Err(Error::InvalidState);
        }
        if current.is_none() || !matches!(self.action, Action::Keep | Action::Rotate) {
            return Err(Error::InvalidState);
        }
        self.action = action;
        Ok(())
    }

    pub fn wake(&mut self, id: TaskId) -> Result<(), Error> {
        #[cfg(feature = "synchronization")]
        if self
            .sync
            .waits
            .get(id.slot)
            .is_some_and(|wait| wait.is_some())
        {
            self.get(id)?;
            return Err(Error::InvalidState);
        }
        self.wake_task(id)
    }

    fn wake_task(&mut self, id: TaskId) -> Result<(), Error> {
        if self.current() == Some(id) && matches!(self.action, Action::Block(_)) {
            self.metadata[id.slot].remaining = QUANTUM;
            self.action = Action::Keep;
        } else if self.get(id)?.state() == State::Blocked {
            self.make_ready(id.slot);
        } else {
            return Err(Error::InvalidState);
        }
        Ok(())
    }

    fn make_ready(&mut self, slot: usize) {
        self.metadata[slot].wait = None;
        self.metadata[slot].remaining = QUANTUM;
        self.set_state(slot, State::Ready);
        self.enqueue(slot);
    }

    pub fn tick(&mut self, now: u32) {
        #[cfg(feature = "synchronization")]
        self.expire_sync(now);
        for slot in 0..N {
            if let Some(Wait::Until(deadline)) = self.metadata[slot].wait
                && reached(now, deadline)
            {
                self.make_ready(slot);
            }
        }

        if let Some(id) = self.current() {
            match self.action {
                Action::Block(Wait::Until(deadline)) if reached(now, deadline) => {
                    self.wake(id).unwrap();
                }
                Action::Keep => {
                    let meta = &mut self.metadata[id.slot];
                    meta.remaining -= 1;
                    if meta.remaining == 0 {
                        meta.remaining = QUANTUM;
                        if self.ready & (1 << meta.priority) != 0 {
                            self.action = Action::Rotate;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Commit on the handler stack. None denotes Idle. The caller saves
    /// the physical outgoing frame before returning to any task.
    pub fn dispatch(&mut self) -> Option<TaskId> {
        let switch = self.needs_dispatch();
        let action = core::mem::replace(&mut self.action, Action::Keep);
        if !switch {
            return self.current();
        }
        if let Some(id) = self.current() {
            match action {
                Action::Block(wait) => {
                    self.metadata[id.slot].wait = Some(wait);
                    self.set_state(id.slot, State::Blocked);
                }
                Action::Exit => self.set_state(id.slot, State::Terminated),
                Action::Keep | Action::Rotate => {
                    self.set_state(id.slot, State::Ready);
                    self.enqueue(id.slot);
                }
            }
        }
        let next = self.pop();
        self.table.current = next;
        if let Some(id) = next {
            self.set_state(id.slot, State::Running);
        }
        next
    }

    /// Bounded diagnostic. Intended for tests and validation builds.
    pub fn consistent(&self) -> bool {
        let mut seen = [false; N];
        for (priority, queue) in self.queues.iter().enumerate() {
            let mut next = queue.head;
            let mut last = NONE;
            while next != NONE {
                let slot = usize::from(next);
                if slot >= N || seen[slot] || usize::from(self.metadata[slot].priority) != priority
                {
                    return false;
                }
                seen[slot] = true;
                last = next;
                next = self.metadata[slot].link;
            }
            if last != queue.tail || (last != NONE) != (self.ready & (1 << priority) != 0) {
                return false;
            }
        }
        #[cfg(feature = "synchronization")]
        if !self.sync_consistent() {
            return false;
        }
        self.table.slots.iter().enumerate().all(|(slot, entry)| {
            let state = entry.task.as_ref().map(Task::state);
            let meta = self.metadata[slot];
            seen[slot] == (state == Some(State::Ready))
                && (self.current() == Some(self.id(slot))) == (state == Some(State::Running))
                && meta.wait.is_some() == (state == Some(State::Blocked))
                && (seen[slot] || meta.link == NONE)
                && (1..=QUANTUM).contains(&meta.remaining)
        })
    }
}

fn reached(now: u32, deadline: u32) -> bool {
    (now.wrapping_sub(deadline) as i32) >= 0
}

#[cfg(test)]
mod tests;
