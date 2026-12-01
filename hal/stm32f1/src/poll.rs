// SPDX-License-Identifier: Apache-2.0
//! Bounded polling for peripheral setup and finalization.

pub struct Budget<'a> {
    steps: &'a mut u32,
    expired: Option<&'a dyn Fn() -> bool>,
}

impl<'a> Budget<'a> {
    pub fn iterations(steps: &'a mut u32) -> Self {
        Self {
            steps,
            expired: None,
        }
    }

    pub fn until(steps: &'a mut u32, expired: &'a dyn Fn() -> bool) -> Self {
        Self {
            steps,
            expired: Some(expired),
        }
    }

    pub(crate) fn step(&mut self) -> bool {
        if *self.steps == 0 || self.expired.is_some_and(|check| check()) {
            return false;
        }
        *self.steps -= 1;
        true
    }
}
