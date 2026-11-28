// SPDX-License-Identifier: Apache-2.0

use super::*;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

fn noop(_: TimerId) {}

#[test]
fn capacity_generation_and_period_bounds() {
    let mut manager = Manager::new();
    assert_eq!(
        manager.create(0, Mode::OneShot, noop),
        Err(Error::InvalidPeriod)
    );
    assert_eq!(
        manager.create(MAX_SLEEP + 1, Mode::OneShot, noop),
        Err(Error::InvalidPeriod)
    );
    let ids: [TimerId; CAPACITY] =
        core::array::from_fn(|_| manager.create(MAX_SLEEP, Mode::OneShot, noop).unwrap());
    assert_eq!(
        manager.create(1, Mode::Periodic, noop),
        Err(Error::CapacityExceeded)
    );
    manager.start(ids[0], 2).unwrap();
    assert_eq!(manager.start(ids[0], 2), Err(Error::Busy));
    assert!(!manager.tick(MAX_SLEEP + 1).ready);
    assert!(manager.tick(MAX_SLEEP + 2).ready);
    manager.destroy(ids[0]).unwrap();
    let current = manager.create(1, Mode::OneShot, noop).unwrap();
    assert_ne!(current, ids[0]);
    assert_eq!(current.slot(), ids[0].slot());
    assert_eq!(manager.stop(ids[0]), Err(Error::InvalidHandle));
    assert!(manager.claim().is_none());
    manager.destroy(current).unwrap();
    manager.slots[current.slot()].generation = u32::MAX;
    assert_eq!(
        manager.create(1, Mode::OneShot, noop),
        Err(Error::CapacityExceeded)
    );
}

#[test]
fn pending_stop_restart_period_and_wrap() {
    let mut manager = Manager::new();
    let one = manager.create(3, Mode::OneShot, noop).unwrap();
    manager.start(one, u32::MAX - 1).unwrap();
    assert!(!manager.tick(u32::MAX).ready);
    assert!(!manager.tick(0).ready);
    assert_eq!(manager.tick(1).newly_pending, 1);
    assert_eq!(manager.state(one), Ok(State::Pending));
    assert!(!manager.is_active(one).unwrap());
    manager.restart(one, 1).unwrap();
    assert!(manager.claim().is_none());
    assert!(!manager.tick(3).ready);
    assert!(manager.tick(4).ready);
    manager.set_period(one, 2, 4).unwrap();
    assert!(manager.claim().is_none());
    assert!(!manager.tick(5).ready);
    assert!(manager.tick(6).ready);
    manager.stop(one).unwrap();
    assert!(manager.claim().is_none());
    assert_eq!(manager.state(one), Ok(State::Inactive));
}

#[test]
fn periodic_phase_coalescing_and_callback_stop_restart() {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let mut manager = Manager::new();
    let id = manager
        .create(4, Mode::Periodic, |_| {
            COUNT.fetch_add(1, Relaxed);
        })
        .unwrap();
    manager.start(id, 10).unwrap();
    assert!(manager.tick(31).ready);
    assert!(manager.is_active(id).unwrap());
    let pending = manager.claim().unwrap();
    assert_eq!(pending.scheduled_at(), 14);
    assert_eq!(manager.state(id), Ok(State::Executing));
    assert_eq!(manager.destroy(id), Err(Error::Busy));
    assert!(!manager.tick(33).ready);
    assert_eq!(manager.tick(34).newly_pending, 1);
    assert!(!manager.tick(38).ready);
    manager.stop(id).unwrap();
    assert_eq!(manager.state(id), Ok(State::Executing));
    let completed = pending.run();
    manager.restart(id, 38).unwrap();
    manager.finish(completed).unwrap();
    assert_eq!(COUNT.load(Relaxed), 1);
    assert!(manager.claim().is_none());
    assert!(!manager.tick(41).ready);
    assert!(manager.tick(42).ready);
    let next = manager.claim().unwrap();
    assert_eq!(next.scheduled_at(), 42);
    manager.finish(next.run()).unwrap();
}

#[test]
fn simultaneous_expiration_rotates_past_a_frequent_timer() {
    let mut manager = Manager::new();
    let ids: [TimerId; CAPACITY] = core::array::from_fn(|index| {
        let mode = if index == 0 {
            Mode::Periodic
        } else {
            Mode::OneShot
        };
        let id = manager.create(1, mode, noop).unwrap();
        manager.start(id, 0).unwrap();
        id
    });
    let due = manager.tick(1);
    assert_eq!(due.newly_pending, u16::MAX);
    assert_eq!(due.expirations, CAPACITY);
    for (index, id) in ids.into_iter().enumerate() {
        let claim = manager.claim().unwrap();
        assert_eq!(claim.id(), id);
        assert_eq!(claim.scheduled_at(), 1);
        manager.finish(claim.run()).unwrap();
        manager.tick(index as u32 + 2);
    }
    let next = manager.claim().unwrap();
    assert_eq!(next.id(), ids[0]);
    assert_eq!(next.scheduled_at(), 2);
}

#[test]
fn service_check_and_wake_share_the_scheduler_transaction() {
    use crate::task::scheduler::{Scheduler, Wait};
    for dispatched in [false, true] {
        let mut manager = Manager::new();
        let mut s = Scheduler::<(), 2>::new();
        let service = s.create("service", 0, ()).unwrap();
        assert_eq!(s.dispatch(), Some(service));
        assert!(manager.claim().is_none());
        s.block_current(Wait::External).unwrap();
        if dispatched {
            assert_eq!(s.dispatch(), None);
        }
        let id = manager.create(1, Mode::OneShot, noop).unwrap();
        manager.start(id, 0).unwrap();
        assert!(manager.tick(1).ready);
        s.wake(service).unwrap();
        assert_eq!(s.dispatch(), Some(service));
        let claim = manager.claim().unwrap();
        assert_eq!(claim.id(), id);
        manager.finish(claim.run()).unwrap();
        assert!(manager.claim().is_none());
        assert!(s.consistent());
    }
}
