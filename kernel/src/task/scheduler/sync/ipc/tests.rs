// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::task::State;
use crate::task::scheduler::{
    sync::{self, Config},
    timer::{self, Manager, Mode, TimerId},
};
extern crate std;
use std::collections::VecDeque;

const A: Message = [1; 32];
const B: Message = [2; 32];
const C: Message = [3; 32];

#[test]
fn ring_boundaries_and_registry() {
    let mut s = Scheduler::<(), 1>::new();
    assert_eq!(s.register_queue(0), Err(Error::InvalidCapacity));
    assert_eq!(s.register_queue(17), Err(Error::InvalidCapacity));
    let one = s.register_queue(1).unwrap();
    let two = s.register_queue(2).unwrap();
    assert_eq!(s.try_receive(one), Err(Error::Empty));
    assert_eq!(s.try_send(one, A), Ok(Delivery::Buffered));
    assert_eq!(s.try_send(one, B), Err(Error::Full));
    assert_eq!(s.try_receive(one), Ok(A));
    assert_eq!(s.try_send(two, A), Ok(Delivery::Buffered));
    assert_eq!(s.try_send(two, B), Ok(Delivery::Buffered));
    assert_eq!(s.try_receive(two), Ok(A));
    assert_eq!(s.try_send(two, C), Ok(Delivery::Buffered));
    assert_eq!(s.try_receive(two), Ok(B));
    assert_eq!(s.try_receive(two), Ok(C));
    for _ in 2..MAX_QUEUES {
        s.register_queue(1).unwrap();
    }
    assert_eq!(s.register_queue(1), Err(Error::CapacityExceeded));
    assert!(s.consistent());
    let mut pooled = Scheduler::<(), 1>::new();
    for _ in 0..BUFFERED_MESSAGES / MAX_DEPTH {
        pooled.register_queue(MAX_DEPTH).unwrap();
    }
    assert_eq!(pooled.register_queue(1), Err(Error::CapacityExceeded));
    assert!(pooled.consistent());
}

#[test]
fn receive_before_and_after_dispatch_versus_timeout_and_cancel() {
    for dispatched in [false, true] {
        for completion in [Ok(Some(A)), Err(Error::Timeout), Err(Error::Cancelled)] {
            let mut s = Scheduler::<(), 1>::new();
            let q = s.register_queue(1).unwrap();
            assert_eq!(
                s.begin_receive(q, Timeout::Forever, 0),
                Err(Error::InvalidContext)
            );
            let receiver = s.create("receiver", 1, ()).unwrap();
            s.dispatch();
            assert_eq!(
                s.begin_receive(q, Timeout::Ticks(MAX_SLEEP + 1), 0),
                Err(Error::InvalidTimeout)
            );
            assert_eq!(s.begin_receive(q, Timeout::Ticks(0), 0), Err(Error::Empty));
            assert_eq!(
                s.begin_receive(q, Timeout::Ticks(2), u32::MAX),
                Ok(Begin::Pending(receiver))
            );
            assert!(s.wake(receiver).is_err());
            assert_eq!(s.cancel_sync(receiver), Err(sync::Error::InvalidTask));
            if dispatched {
                assert_eq!(s.dispatch(), None);
                assert_eq!(s.get(receiver).unwrap().state(), State::Blocked);
            }
            s.tick(0);
            match completion {
                Err(Error::Timeout) => s.tick(1),
                Err(Error::Cancelled) => s.cancel_ipc(receiver).unwrap(),
                _ => {}
            }
            let delivery = if completion.is_ok() {
                Delivery::Handoff
            } else {
                Delivery::Buffered
            };
            assert_eq!(s.try_send(q, A), Ok(delivery));
            assert_eq!(s.cancel_ipc(receiver), Err(Error::InvalidTask));
            s.tick(1);
            assert_eq!(s.dispatch(), Some(receiver));
            assert_eq!(s.finish_sync(receiver), Err(sync::Error::InvalidTask));
            assert!(s.exit_current().is_err());
            assert_eq!(s.finish_ipc(receiver), completion);
            assert_eq!(s.finish_ipc(receiver), Err(Error::InvalidTask));
            assert_eq!(
                s.try_receive(q),
                if completion.is_ok() {
                    Err(Error::Empty)
                } else {
                    Ok(A)
                }
            );
            s.exit_current().unwrap();
            s.dispatch();
            s.reap(receiver).unwrap();
            let replacement = s.create("reused", 1, ()).unwrap();
            s.dispatch();
            assert_ne!(receiver, replacement);
            assert_eq!(s.cancel_ipc(receiver), Err(Error::InvalidTask));
            assert!(s.consistent());
        }
    }
}

#[test]
fn sender_grant_reserves_capacity_and_waiters_use_priority_then_fifo() {
    let mut s = Scheduler::<(), 4>::new();
    let q = s.register_queue(1).unwrap();
    s.try_send(q, [0; 32]).unwrap();
    let mut waiters = VecDeque::new();
    for (priority, message) in [(4, A), (4, B), (2, C)] {
        let task = s.create("producer", priority, ()).unwrap();
        s.dispatch();
        assert_eq!(
            s.begin_send(q, message, Timeout::Forever, 0),
            Ok(Begin::Pending(task))
        );
        s.dispatch();
        waiters.push_back(task);
    }
    assert_eq!(s.try_receive(q), Ok([0; 32]));
    assert_eq!(s.try_send(q, [9; 32]), Err(Error::Full));
    assert_eq!(s.try_receive(q), Ok(C));
    assert_eq!(s.try_receive(q), Ok(A));
    assert_eq!(s.try_receive(q), Ok(B));
    waiters.rotate_right(1);
    for task in waiters {
        assert_eq!(s.dispatch(), Some(task));
        assert_eq!(s.cancel_ipc(task), Err(Error::InvalidTask));
        assert_eq!(s.finish_ipc(task), Ok(None));
        s.exit_current().unwrap();
    }
    assert_eq!(s.dispatch(), None);
    assert!(s.consistent());
}

#[test]
fn ipc_receiver_uses_inherited_priority() {
    let mut s = Scheduler::<(), 4>::new();
    let q = s.register_queue(2).unwrap();
    let mutex = s.register_sync(Config::Mutex).unwrap();
    let owner = s.create("owner", 6, ()).unwrap();
    s.dispatch();
    s.begin_sync(mutex, sync::Request::Lock, Timeout::NoWait, 0)
        .unwrap();
    s.begin_receive(q, Timeout::Forever, 0).unwrap();
    let other = s.create("other", 3, ()).unwrap();
    assert_eq!(s.dispatch(), Some(other));
    s.begin_receive(q, Timeout::Forever, 0).unwrap();
    let donor = s.create("donor", 1, ()).unwrap();
    assert_eq!(s.dispatch(), Some(donor));
    assert_eq!(
        s.begin_sync(mutex, sync::Request::Lock, Timeout::Forever, 0),
        Ok(sync::Begin::Pending(donor))
    );
    assert_eq!(s.dispatch(), None);
    assert_eq!(s.priority(owner), Ok(1));
    assert_eq!(s.try_send(q, A), Ok(Delivery::Handoff));
    assert_eq!(s.try_send(q, B), Ok(Delivery::Handoff));
    assert_eq!(s.dispatch(), Some(owner));
    assert_eq!(s.finish_ipc(owner), Ok(Some(A)));
    assert_eq!(s.unlock_sync(mutex), Ok(Some(donor)));
    assert_eq!(s.dispatch(), Some(donor));
    assert_eq!(s.finish_sync(donor), Ok(0));
    s.unlock_sync(mutex).unwrap();
    s.exit_current().unwrap();
    assert_eq!(s.dispatch(), Some(other));
    assert_eq!(s.finish_ipc(other), Ok(Some(B)));
    assert!(s.consistent());
}

fn callback(_: TimerId) {}

#[derive(Clone, Copy)]
enum WaitFor {
    Send(Message),
    Receive,
}

#[test]
fn mixed_reference_at_least_100000_operations() {
    const SEED: u32 = 0xa179_7b5d;
    let mut rng = SEED;
    let mut s = Scheduler::<(), 2>::new();
    let mut timers = Manager::new();
    let mut timer = timers.create(3, Mode::Periodic, callback).unwrap();
    let mut old_timer = None;
    let mut timer_due: Option<u64> = None;
    let mut timer_pending: Option<u64> = None;
    let mut clock = u64::from(u32::MAX) - 50;
    let q = s.register_queue(3).unwrap();
    let mut fifo = VecDeque::new();
    let mut task = s.create("task", 1, ()).unwrap();
    let mut retired = None;
    let mut wait = None::<(WaitFor, u64)>;
    let mut result = None;
    s.dispatch();
    let mut operations = 0;
    for step in 0..150_000u32 {
        operations += 1;
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let message = [0, 4, 8, 12, 16, 20, 24, 28]
            .into_iter()
            .fold([0; 32], |mut data, i| {
                data[i..i + 4].copy_from_slice(&step.wrapping_add(i as u32).to_le_bytes());
                data
            });
        let diagnostic = (SEED, step, rng);
        match rng % 16 {
            0 | 1 => {
                let expected = if matches!(wait, Some((WaitFor::Receive, _))) {
                    wait = None;
                    result = Some(Ok(Some(message)));
                    Ok(Delivery::Handoff)
                } else if fifo.len() == 3 {
                    Err(Error::Full)
                } else {
                    fifo.push_back(message);
                    Ok(Delivery::Buffered)
                };
                assert_eq!(s.try_send(q, message), expected, "{diagnostic:?}");
            }
            2 | 3 => {
                let expected = fifo.pop_front().ok_or(Error::Empty);
                if let Some((WaitFor::Send(value), _)) = wait {
                    fifo.push_back(value);
                    wait = None;
                    result = Some(Ok(None));
                }
                assert_eq!(s.try_receive(q), expected, "{diagnostic:?}");
            }
            4 if wait.is_none() && result.is_none() => {
                assert_eq!(s.dispatch(), Some(task));
                if fifo.len() == 3 {
                    assert_eq!(
                        s.begin_send(q, message, Timeout::Ticks(3), clock as u32),
                        Ok(Begin::Pending(task))
                    );
                    wait = Some((WaitFor::Send(message), clock + 3));
                } else if fifo.is_empty() {
                    assert_eq!(
                        s.begin_receive(q, Timeout::Ticks(2), clock as u32),
                        Ok(Begin::Pending(task))
                    );
                    wait = Some((WaitFor::Receive, clock + 2));
                } else {
                    operations -= 1;
                }
            }
            5 => {
                let expectation = if wait.take().is_some() {
                    result = Some(Err(Error::Cancelled));
                    Ok(())
                } else {
                    Err(Error::InvalidTask)
                };
                assert_eq!(s.cancel_ipc(task), expectation, "{diagnostic:?}");
            }
            6 | 7 => {
                clock += u64::from((rng >> 8) % 7 + 1);
                s.tick(clock as u32);
                if wait.is_some_and(|(_, deadline)| clock >= deadline) {
                    wait = None;
                    result = Some(Err(Error::Timeout));
                }
                if let Some(due) = timer_due.filter(|&due| clock >= due) {
                    timer_pending.get_or_insert(due);
                    timer_due = Some(due + ((clock - due) / 3 + 1) * 3);
                }
                assert_eq!(timers.tick(clock as u32).ready, timer_pending.is_some());
            }
            8 => {
                let next = s.dispatch();
                assert_eq!(next, wait.is_none().then_some(task));
                if let Some(expected) = result.take() {
                    assert_eq!(s.finish_ipc(task), expected, "{diagnostic:?}");
                }
            }
            9 if wait.is_none() && result.is_none() => {
                s.dispatch();
                s.exit_current().unwrap();
                s.dispatch();
                s.reap(task).unwrap();
                retired = Some(task);
                task = s.create("replacement", 1, ()).unwrap();
                assert_eq!(s.dispatch(), Some(task));
            }
            10 => {
                let expected = if timer_due.is_some() {
                    Err(timer::Error::Busy)
                } else {
                    timer_due = Some(clock + 3);
                    Ok(())
                };
                assert_eq!(
                    timers.start(timer, clock as u32),
                    expected,
                    "{diagnostic:?}"
                );
            }
            11 => {
                timers.restart(timer, clock as u32).unwrap();
                timer_due = Some(clock + 3);
                timer_pending = None;
            }
            12 => {
                timers.stop(timer).unwrap();
                timer_due = None;
                timer_pending = None;
            }
            13 => {
                assert_eq!(
                    timers.claim().map(|claim| {
                        let due = claim.scheduled_at();
                        timers.finish(claim.run()).unwrap();
                        due
                    }),
                    timer_pending.take().map(|due| due as u32),
                    "{diagnostic:?}"
                );
            }
            14 => {
                timers.destroy(timer).unwrap();
                old_timer = Some(timer);
                timer = timers.create(3, Mode::Periodic, callback).unwrap();
                timer_pending = None;
                timer_due = None;
            }
            _ => operations -= 1,
        }
        assert!(s.consistent(), "{diagnostic:?}");
        let ring = &s.sync.ipc.rings[s.ring_index(q).unwrap()];
        for (offset, expected) in fifo.iter().enumerate() {
            let cell = usize::from(ring.start)
                + (usize::from(ring.head) + offset) % usize::from(ring.status.capacity);
            assert_eq!(&s.sync.ipc.data[cell], expected, "{diagnostic:?}");
        }
        assert_eq!(
            usize::from(s.queue_status(q).unwrap().len),
            fifo.len(),
            "{diagnostic:?}"
        );
        assert_eq!(
            timers.state(timer),
            Ok(if timer_pending.is_some() {
                timer::State::Pending
            } else if timer_due.is_some() {
                timer::State::Active
            } else {
                timer::State::Inactive
            }),
            "{diagnostic:?}"
        );
        if let Some(task) = retired {
            assert!(s.get(task).is_err(), "{diagnostic:?}");
        }
        if let Some(id) = old_timer {
            assert_eq!(
                timers.state(id),
                Err(timer::Error::InvalidHandle),
                "{diagnostic:?}"
            );
        }
    }
    assert!(operations >= 100_000, "only {operations} mixed operations");
}
