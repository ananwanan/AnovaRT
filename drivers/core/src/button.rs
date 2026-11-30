// SPDX-License-Identifier: Apache-2.0
//! Allocation-free button debouncing and bounded event delivery.

use crate::{DeviceError, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ButtonEvent {
    Pressed,
    Released,
}

pub struct Button {
    active_high: bool,
    debounce_ticks: u32,
    stable: bool,
    candidate: bool,
    since: u32,
    pending: Option<ButtonEvent>,
    dropped: u32,
}

impl Button {
    pub fn new(active_high: bool, debounce_ticks: u32, level: bool, now: u32) -> Result<Self> {
        if !(1..=i32::MAX as u32).contains(&debounce_ticks) {
            return Err(DeviceError::InvalidArgument);
        }
        let pressed = level == active_high;
        Ok(Self {
            active_high,
            debounce_ticks,
            stable: pressed,
            candidate: pressed,
            since: now,
            pending: None,
            dropped: 0,
        })
    }

    /// Call in task context on edge delivery and at the debounce deadline.
    /// Periodic sampling is also supported. Use the same wrapping tick source
    /// for all calls and service the button at least once per counter wrap.
    /// Set edge_seen if EXTI saw activity even when the level returned to the candidate.
    pub fn observe(&mut self, level: bool, now: u32, edge_seen: bool) {
        let pressed = level == self.active_high;
        if edge_seen || pressed != self.candidate {
            self.candidate = pressed;
            self.since = now;
        }
        if self.stable != self.candidate && now.wrapping_sub(self.since) >= self.debounce_ticks {
            self.stable = self.candidate;
            let event = if self.stable {
                ButtonEvent::Pressed
            } else {
                ButtonEvent::Released
            };
            if self.pending.is_none() {
                self.pending = Some(event);
            } else {
                self.dropped = self.dropped.saturating_add(1);
            }
        }
    }

    pub fn pressed(&self) -> bool {
        self.stable
    }

    pub fn take_event(&mut self) -> Option<ButtonEvent> {
        self.pending.take()
    }

    pub fn dropped_events(&self) -> u32 {
        self.dropped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounce_hold_release_and_wrap() {
        let mut button = Button::new(false, 4, true, u32::MAX - 4).unwrap();
        button.observe(false, u32::MAX - 3, true);
        button.observe(true, u32::MAX - 2, true);
        button.observe(false, u32::MAX - 1, true);
        button.observe(false, 1, false);
        assert_eq!(button.take_event(), None);
        button.observe(false, 2, false);
        assert_eq!(button.take_event(), Some(ButtonEvent::Pressed));
        button.observe(false, 20, false);
        assert_eq!(button.take_event(), None);
        button.observe(true, 21, true);
        button.observe(true, 25, false);
        assert_eq!(button.take_event(), Some(ButtonEvent::Released));
    }

    #[test]
    fn overflow_preserves_state_and_buttons_are_independent() {
        let mut first = Button::new(true, 1, false, 0).unwrap();
        let mut second = Button::new(false, 1, true, 0).unwrap();
        first.observe(true, 0, true);
        first.observe(true, 1, false);
        first.observe(false, 2, true);
        first.observe(false, 3, false);
        assert!(!first.pressed());
        assert_eq!(first.dropped_events(), 1);
        assert_eq!(first.take_event(), Some(ButtonEvent::Pressed));
        assert_eq!(second.take_event(), None);
    }

    #[test]
    fn coalesced_edge_restarts_the_debounce_window() {
        let mut button = Button::new(true, 4, false, 0).unwrap();
        button.observe(true, 1, true);
        button.observe(true, 4, true);
        button.observe(true, 5, false);
        assert!(!button.pressed());
        button.observe(true, 8, false);
        assert!(button.pressed());
    }
}
