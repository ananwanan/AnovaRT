// SPDX-License-Identifier: Apache-2.0
use super::*;

#[test]
fn strict_priority_and_fifo_rotation() {
    let mut s = Scheduler::<(), 4>::new();
    let a = s.create("a", 2, ()).unwrap();
    let b = s.create("b", 2, ()).unwrap();
    let low = s.create("low", 3, ()).unwrap();
    assert_eq!(s.dispatch(), Some(a));
    for now in 1..u32::from(QUANTUM) {
        s.tick(now);
        assert!(!s.needs_dispatch());
    }
    let high = s.create("high", 0, ()).unwrap();
    assert_eq!(s.dispatch(), Some(high));
    for now in 0..20 {
        s.tick(now);
        assert!(!s.needs_dispatch());
    }
    s.exit_current().unwrap();
    assert_eq!(s.dispatch(), Some(b));
    s.yield_current().unwrap();
    assert_eq!(s.dispatch(), Some(a));
    s.tick(21);
    assert_eq!(s.dispatch(), Some(b));
    assert_eq!(s.get(low).unwrap().state(), State::Ready);
    assert!(s.consistent());
}

#[test]
fn sleep_wrap_early_wake_and_pending_wake() {
    let mut s = Scheduler::<(), 2>::new();
    let a = s.create("a", 0, ()).unwrap();
    let b = s.create("b", 1, ()).unwrap();
    assert_eq!(s.dispatch(), Some(a));
    assert_eq!(s.sleep_current(0, MAX_SLEEP + 1), Err(Error::InvalidState));
    s.sleep_current(u32::MAX - 1, 3).unwrap();
    assert_eq!(s.dispatch(), Some(b));
    s.block_current(Wait::External).unwrap();
    assert_eq!(s.dispatch(), None);
    s.tick(0);
    assert!(!s.needs_dispatch());
    s.tick(1);
    assert_eq!(s.dispatch(), Some(a));
    s.sleep_current(1, 99).unwrap();
    assert_eq!(s.dispatch(), None);
    s.wake(a).unwrap();
    assert_eq!(s.wake(a), Err(Error::InvalidState));
    assert_eq!(s.dispatch(), Some(a));
    s.block_current(Wait::External).unwrap();
    s.wake(a).unwrap();
    assert_eq!(s.dispatch(), Some(a));
    s.sleep_current(100, 1).unwrap();
    s.tick(101);
    assert_eq!(s.dispatch(), Some(a));
    s.tick(102);
    assert!(!s.needs_dispatch());
    assert!(s.consistent());
}

#[test]
fn exhaustion_reap_and_reuse() {
    let mut s = Scheduler::<_, 1>::new();
    assert_eq!(
        s.create("idle", IDLE_PRIORITY, 1),
        Err((Error::InvalidState, 1))
    );
    let old = s.create("old", 30, 2).unwrap();
    assert_eq!(s.create("overflow", 30, 3), Err((Error::Full, 3)));
    assert_eq!(s.dispatch(), Some(old));
    assert_eq!(s.reap(old), Err(Error::InvalidState));
    s.exit_current().unwrap();
    assert_eq!(s.wake(old), Err(Error::InvalidState));
    assert_eq!(s.dispatch(), None);
    assert_eq!(s.wake(old), Err(Error::InvalidState));
    assert_eq!(s.reap(old), Ok(2));
    let new = s.create("new", 0, 4).unwrap();
    assert_ne!(new, old);
    assert_eq!(s.wake(old), Err(Error::UnknownTask));
    assert_eq!(s.reap(old), Err(Error::UnknownTask));
    assert!(s.consistent());
}

#[test]
fn seeded_state_machine() {
    let mut s = Scheduler::<(), 8>::new();
    let mut ids = [None; 8];
    let mut random = 0x157f_28dbu32;
    let mut now = u32::MAX - 250;
    for _ in 0..100_000 {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        let id = &mut ids[(random >> 8) as usize % 8];
        match random % 9 {
            0 if id.is_none() => *id = s.create("worker", ((random >> 16) % 31) as u8, ()).ok(),
            1 => {
                let _ = s.yield_current();
            }
            2 => {
                let _ = s.sleep_current(now, (random >> 24) % 20);
            }
            3 => {
                let _ = s.block_current(Wait::External);
            }
            4 => {
                let _ = s.exit_current();
            }
            5 => {
                if let Some(task) = *id {
                    let _ = s.wake(task);
                }
            }
            6 => {
                if let Some(task) = *id
                    && s.reap(task).is_ok()
                {
                    *id = None;
                }
            }
            7 => {
                now = now.wrapping_add(1);
                s.tick(now);
            }
            _ => {
                let selected = s.dispatch();
                if let Some(task) = selected {
                    let priority = s.priority(task).unwrap();
                    assert!(ids.iter().flatten().all(|&id| {
                        s.get(id).unwrap().state() != State::Ready
                            || s.priority(id).unwrap() >= priority
                    }));
                } else {
                    assert!(!s.needs_dispatch());
                }
            }
        }
        assert!(s.consistent(), "seed state {random:#x}");
    }
}
