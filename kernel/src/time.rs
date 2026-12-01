// SPDX-License-Identifier: Apache-2.0
//! An allocation-free wrapping count of delivered one-millisecond ticks.

use core::sync::atomic::{AtomicU32, Ordering};

pub const TICK_HZ: u32 = 1_000;

/// A deadline within a half cycle of the current wrapping tick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Deadline(u32);

impl Deadline {
    pub const fn after(now: u32, delay: u32) -> Option<Self> {
        if delay == 0 || delay > i32::MAX as u32 {
            return None;
        }
        Some(Self(now.wrapping_add(delay)))
    }

    /// The caller supplies an absolute tick within half a wrapping cycle.
    pub const fn at(tick: u32) -> Self {
        Self(tick)
    }

    pub const fn tick(self) -> u32 {
        self.0
    }

    /// Returns zero once the deadline has been reached.
    pub const fn remaining(self, now: u32) -> u32 {
        let delta = self.0.wrapping_sub(now) as i32;
        if delta > 0 { delta as u32 } else { 0 }
    }
}

/// One writer advances the clock. Readers can sample from any context.
pub struct Timebase(AtomicU32);

impl Timebase {
    pub const fn new(initial_ticks: u32) -> Self {
        Self(AtomicU32::new(initial_ticks))
    }

    pub fn tick(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    /// Rebase a quiescent test timebase. Serialize with its tick writer.
    #[cfg(feature = "ipc-timers")]
    pub fn set_test_ticks(&self, ticks: u32) {
        self.0.store(ticks, Ordering::Relaxed);
    }

    pub fn ticks(&self) -> u32 {
        self.0.load(Ordering::Relaxed)
    }

    /// Wraps every 2^32 ticks. Masked ticks can coalesce in the hardware.
    pub fn uptime_ms(&self) -> u32 {
        self.ticks()
    }

    /// Valid when fewer than 2^32 ticks have elapsed since the sample.
    pub fn elapsed_since(&self, start: u32) -> u32 {
        self.ticks().wrapping_sub(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_and_elapsed() {
        let clock = Timebase::new(u32::MAX);
        assert_eq!(clock.uptime_ms(), u32::MAX);
        clock.tick();
        assert_eq!(clock.ticks(), 0);
        clock.tick();
        assert_eq!(clock.elapsed_since(u32::MAX), 2);
    }

    #[test]
    fn finite_deadline_across_wrap() {
        let deadline = Deadline::after(u32::MAX - 1, 4).unwrap();
        assert_eq!(deadline.tick(), 2);
        assert_eq!(deadline.remaining(u32::MAX), 3);
        assert_eq!(deadline.remaining(0), 2);
        assert_eq!(deadline.remaining(1), 1);
        assert_eq!(deadline.remaining(2), 0);
        assert_eq!(deadline.remaining(3), 0);
        assert_eq!(Deadline::after(0, 0), None);
        assert_eq!(Deadline::after(0, i32::MAX as u32 + 1), None);
    }
}
