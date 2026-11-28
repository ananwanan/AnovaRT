// SPDX-License-Identifier: Apache-2.0
//! Allocation-free software timers driven by serialized, delivered ticks.

use super::{MAX_SLEEP, reached};

pub const CAPACITY: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimerId {
    slot: u8,
    generation: u32,
}

impl TimerId {
    pub fn slot(self) -> usize {
        usize::from(self.slot)
    }
}

pub type Callback = fn(TimerId);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    OneShot,
    Periodic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidPeriod,
    InvalidHandle,
    InvalidContext,
    CapacityExceeded,
    Busy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Inactive,
    Active,
    Pending,
    Executing,
}

#[derive(Clone, Copy)]
struct Timer {
    period: u32,
    mode: Mode,
    callback: Callback,
    deadline: Option<u32>,
    pending: Option<u32>,
    executing: bool,
}

#[derive(Clone, Copy)]
struct Slot {
    generation: u32,
    timer: Option<Timer>,
}

/// A committed callback. Run it outside the scheduler transaction, then
/// return the claim to its issuing manager.
pub struct Claim {
    id: TimerId,
    callback: Callback,
    scheduled_at: u32,
}

impl Claim {
    pub fn id(&self) -> TimerId {
        self.id
    }

    pub fn scheduled_at(&self) -> u32 {
        self.scheduled_at
    }

    pub fn run(self) -> Completed {
        (self.callback)(self.id);
        Completed(self.id)
    }
}

/// Receipt for a callback that ran to completion.
pub struct Completed(TimerId);

pub struct Tick {
    pub ready: bool,
    pub newly_pending: u16,
    pub expirations: usize,
}

pub struct Manager {
    slots: [Slot; CAPACITY],
    cursor: usize,
}

impl Default for Manager {
    fn default() -> Self {
        Self::new()
    }
}

impl Manager {
    pub const fn new() -> Self {
        Self {
            slots: [Slot {
                generation: 0,
                timer: None,
            }; CAPACITY],
            cursor: 0,
        }
    }

    pub fn create(
        &mut self,
        period: u32,
        mode: Mode,
        callback: Callback,
    ) -> Result<TimerId, Error> {
        Self::validate_period(period)?;
        let (index, slot) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, slot)| slot.timer.is_none() && slot.generation < u32::MAX)
            .ok_or(Error::CapacityExceeded)?;
        slot.generation += 1;
        slot.timer = Some(Timer {
            period,
            mode,
            callback,
            deadline: None,
            pending: None,
            executing: false,
        });
        Ok(TimerId {
            slot: index as u8,
            generation: slot.generation,
        })
    }

    fn validate_period(period: u32) -> Result<(), Error> {
        if !(1..=MAX_SLEEP).contains(&period) {
            return Err(Error::InvalidPeriod);
        }
        Ok(())
    }

    fn slot(&self, id: TimerId) -> Result<&Slot, Error> {
        self.slots
            .get(usize::from(id.slot))
            .filter(|slot| slot.generation == id.generation && slot.timer.is_some())
            .ok_or(Error::InvalidHandle)
    }

    fn timer_mut(&mut self, id: TimerId) -> Result<&mut Timer, Error> {
        self.slot(id)?;
        Ok(self.slots[usize::from(id.slot)].timer.as_mut().unwrap())
    }

    pub fn state(&self, id: TimerId) -> Result<State, Error> {
        let timer = self.slot(id)?.timer.unwrap();
        Ok(match (timer.executing, timer.pending, timer.deadline) {
            (true, _, _) => State::Executing,
            (_, Some(_), _) => State::Pending,
            (_, _, Some(_)) => State::Active,
            _ => State::Inactive,
        })
    }

    pub fn is_active(&self, id: TimerId) -> Result<bool, Error> {
        Ok(self.slot(id)?.timer.unwrap().deadline.is_some())
    }

    pub fn start(&mut self, id: TimerId, now: u32) -> Result<(), Error> {
        let timer = self.timer_mut(id)?;
        if timer.deadline.is_some() || timer.pending.is_some() || timer.executing {
            return Err(Error::Busy);
        }
        timer.deadline = Some(now.wrapping_add(timer.period));
        Ok(())
    }

    pub fn restart(&mut self, id: TimerId, now: u32) -> Result<(), Error> {
        let timer = self.timer_mut(id)?;
        timer.pending = None;
        timer.deadline = Some(now.wrapping_add(timer.period));
        Ok(())
    }

    /// Active and pending timers are rearmed from now. Stopped timers
    /// retain the new period for their next explicit start.
    pub fn set_period(&mut self, id: TimerId, period: u32, now: u32) -> Result<(), Error> {
        Self::validate_period(period)?;
        let timer = self.timer_mut(id)?;
        timer.period = period;
        if timer.deadline.is_some() || timer.pending.is_some() {
            timer.pending = None;
            timer.deadline = Some(now.wrapping_add(period));
        }
        Ok(())
    }

    pub fn stop(&mut self, id: TimerId) -> Result<(), Error> {
        let timer = self.timer_mut(id)?;
        timer.deadline = None;
        timer.pending = None;
        Ok(())
    }

    pub fn destroy(&mut self, id: TimerId) -> Result<(), Error> {
        if self.timer_mut(id)?.executing {
            return Err(Error::Busy);
        }
        self.slots[usize::from(id.slot)].timer = None;
        Ok(())
    }

    /// Return whether any unclaimed callback can run. The caller must
    /// visit all delivered ticks, or skip at most half the tick range.
    pub fn tick(&mut self, now: u32) -> Tick {
        let mut tick = Tick {
            ready: false,
            newly_pending: 0,
            expirations: 0,
        };
        for (index, slot) in self.slots.iter_mut().enumerate() {
            let Some(timer) = slot.timer.as_mut() else {
                continue;
            };
            if let Some(deadline) = timer.deadline.filter(|&due| reached(now, due)) {
                tick.expirations += 1;
                if timer.pending.is_none() {
                    timer.pending = Some(deadline);
                    tick.newly_pending |= 1 << index;
                }
                timer.deadline = match timer.mode {
                    Mode::OneShot => None,
                    Mode::Periodic => {
                        let phase = now.wrapping_sub(deadline) % timer.period;
                        Some(now.wrapping_add(timer.period - phase))
                    }
                };
            }
            tick.ready |= timer.pending.is_some() && !timer.executing;
        }
        tick
    }

    pub fn claim(&mut self) -> Option<Claim> {
        for offset in 0..CAPACITY {
            let index = (self.cursor + offset) % CAPACITY;
            let slot = &mut self.slots[index];
            if let Some(timer) = slot.timer.as_mut()
                && !timer.executing
                && let Some(scheduled_at) = timer.pending.take()
            {
                timer.executing = true;
                self.cursor = (index + 1) % CAPACITY;
                return Some(Claim {
                    id: TimerId {
                        slot: index as u8,
                        generation: slot.generation,
                    },
                    callback: timer.callback,
                    scheduled_at,
                });
            }
        }
        None
    }

    pub fn finish(&mut self, completed: Completed) -> Result<(), Error> {
        let timer = self.timer_mut(completed.0)?;
        if !timer.executing {
            return Err(Error::InvalidHandle);
        }
        timer.executing = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
