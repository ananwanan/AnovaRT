// SPDX-License-Identifier: Apache-2.0

use super::*;

fn pending<const N: usize>(
    scheduler: &mut Scheduler<(), N>,
    object: Object,
    request: Request,
    timeout: Timeout,
    now: u32,
) -> TaskId {
    let task = scheduler.current().unwrap();
    assert_eq!(
        scheduler.begin_sync(object, request, timeout, now),
        Ok(Begin::Pending(task))
    );
    task
}

fn acquire<const N: usize>(scheduler: &mut Scheduler<(), N>, object: Object) {
    assert_eq!(
        scheduler.begin_sync(object, Request::Lock, Timeout::NoWait, 0),
        Ok(Begin::Complete(0))
    );
}

#[test]
fn registration_counting_and_invalid_configurations() {
    let mut scheduler = Scheduler::<(), 2>::new();
    assert_eq!(
        scheduler.register_sync(Config::Semaphore { initial: 1, max: 0 }),
        Err(Error::InvalidArgument)
    );
    assert_eq!(
        scheduler.register_sync(Config::Semaphore { initial: 3, max: 2 }),
        Err(Error::InvalidArgument)
    );
    let sem = scheduler
        .register_sync(Config::Semaphore { initial: 2, max: 2 })
        .unwrap();
    assert_eq!(scheduler.give_sync(sem), Err(Error::Overflow));
    assert_eq!(
        scheduler.begin_sync(sem, Request::Take, Timeout::Forever, 0),
        Err(Error::InvalidContext)
    );
    scheduler.create("task", 1, ()).unwrap();
    scheduler.dispatch();
    assert_eq!(
        scheduler.begin_sync(
            sem,
            Request::Take,
            Timeout::Ticks(super::super::MAX_SLEEP + 1),
            0
        ),
        Err(Error::InvalidArgument)
    );
    for _ in 0..2 {
        assert_eq!(
            scheduler.begin_sync(sem, Request::Take, Timeout::NoWait, 0),
            Ok(Begin::Complete(0))
        );
    }
    assert_eq!(
        scheduler.begin_sync(sem, Request::Take, Timeout::Ticks(0), 0),
        Err(Error::WouldBlock)
    );
    scheduler.give_sync(sem).unwrap();
    assert_eq!(
        scheduler.begin_sync(sem, Request::Take, Timeout::NoWait, 0),
        Ok(Begin::Complete(0))
    );
    for _ in 1..OBJECT_CAPACITY {
        scheduler.register_sync(Config::Mutex).unwrap();
    }
    assert_eq!(
        scheduler.register_sync(Config::Event),
        Err(Error::CapacityExceeded)
    );
}

#[test]
fn notification_and_timeout_commit_once_before_or_after_dispatch() {
    for dispatch in [false, true] {
        for expire_first in [false, true] {
            let mut scheduler = Scheduler::<(), 1>::new();
            let task = scheduler.create("waiter", 0, ()).unwrap();
            let sem = scheduler
                .register_sync(Config::Semaphore { initial: 0, max: 1 })
                .unwrap();
            assert_eq!(scheduler.dispatch(), Some(task));
            pending(
                &mut scheduler,
                sem,
                Request::Take,
                Timeout::Ticks(2),
                u32::MAX,
            );
            assert_eq!(
                scheduler.begin_sync(sem, Request::Take, Timeout::Forever, 0),
                Err(Error::InvalidTask)
            );
            assert!(scheduler.wake(task).is_err());
            if dispatch {
                assert_eq!(scheduler.dispatch(), None);
            }
            scheduler.tick(0);
            if expire_first {
                scheduler.tick(1);
            }
            scheduler.give_sync(sem).unwrap();
            scheduler.tick(1);
            assert_eq!(scheduler.dispatch(), Some(task));
            let expected = if expire_first {
                Err(Error::Timeout)
            } else {
                Ok(0)
            };
            assert_eq!(scheduler.finish_sync(task), expected);
            assert_eq!(scheduler.finish_sync(task), Err(Error::InvalidTask));
            assert_eq!(scheduler.cancel_sync(task), Err(Error::InvalidTask));
            assert_eq!(
                scheduler.begin_sync(sem, Request::Take, Timeout::NoWait, 1),
                if expire_first {
                    Ok(Begin::Complete(0))
                } else {
                    Err(Error::WouldBlock)
                }
            );
            assert!(scheduler.consistent());
        }
    }
}

#[test]
fn semaphore_prefers_effective_priority_then_fifo_after_middle_removal() {
    let mut scheduler = Scheduler::<(), 5>::new();
    let sem = scheduler
        .register_sync(Config::Semaphore { initial: 0, max: 1 })
        .unwrap();
    let [a, b, c, d] = [5, 5, 5, 1].map(|priority| {
        let task = scheduler.create("waiter", priority, ()).unwrap();
        assert_eq!(scheduler.dispatch(), Some(task));
        pending(&mut scheduler, sem, Request::Take, Timeout::Forever, 0);
        assert_eq!(scheduler.dispatch(), None);
        task
    });
    scheduler.cancel_sync(b).unwrap();
    for id in [d, b, a, c] {
        if id != b {
            scheduler.give_sync(sem).unwrap();
        }
        assert_eq!(scheduler.dispatch(), Some(id));
        assert_eq!(
            scheduler.finish_sync(id),
            if id == b {
                Err(Error::Cancelled)
            } else {
                Ok(0)
            }
        );
        scheduler.exit_current().unwrap();
        scheduler.dispatch();
        scheduler.reap(id).unwrap();
    }
    let replacement = scheduler.create("replacement", 0, ()).unwrap();
    assert_ne!(replacement, a);
    assert_eq!(scheduler.cancel_sync(a), Err(Error::InvalidTask));
    assert!(scheduler.consistent());
}

#[test]
fn mutex_direct_handoff_and_partial_restore() {
    let mut scheduler = Scheduler::<(), 4>::new();
    let a = scheduler.register_sync(Config::Mutex).unwrap();
    let b = scheduler.register_sync(Config::Mutex).unwrap();
    let low = scheduler.create("low", 20, ()).unwrap();
    scheduler.dispatch();
    acquire(&mut scheduler, a);
    acquire(&mut scheduler, b);
    assert_eq!(scheduler.check_sync_exit(), Err(Error::OwnerExited));
    assert!(scheduler.exit_current().is_err());
    let middle = scheduler.create("middle", 10, ()).unwrap();
    scheduler.dispatch();
    assert_eq!(scheduler.unlock_sync(a), Err(Error::NotOwner));
    assert_eq!(
        scheduler.begin_sync(a, Request::Lock, Timeout::NoWait, 0),
        Err(Error::WouldBlock)
    );
    pending(&mut scheduler, b, Request::Lock, Timeout::Forever, 0);
    assert_eq!(scheduler.dispatch(), Some(low));
    let high = scheduler.create("high", 2, ()).unwrap();
    scheduler.dispatch();
    pending(&mut scheduler, a, Request::Lock, Timeout::Forever, 0);
    scheduler.create("interloper", 8, ()).unwrap();
    assert_eq!(scheduler.dispatch(), Some(low));
    assert_eq!(scheduler.priority(low), Ok(2));
    assert_eq!(scheduler.base_priority(low), Ok(20));
    scheduler.unlock_sync(a).unwrap();
    assert_eq!(scheduler.priority(low), Ok(10));
    assert_eq!(scheduler.dispatch(), Some(high));
    assert_eq!(scheduler.finish_sync(high), Ok(0));
    assert_eq!(
        scheduler.begin_sync(a, Request::Lock, Timeout::NoWait, 0),
        Err(Error::Deadlock)
    );
    scheduler.unlock_sync(a).unwrap();
    scheduler.exit_current().unwrap();
    scheduler.dispatch();
    scheduler.sleep_current(0, 1).unwrap();
    assert_eq!(scheduler.dispatch(), Some(low));
    scheduler.unlock_sync(b).unwrap();
    assert_eq!(scheduler.priority(low), Ok(20));
    assert_eq!(scheduler.dispatch(), Some(middle));
    assert_eq!(scheduler.finish_sync(middle), Ok(0));
    scheduler.unlock_sync(b).unwrap();
    assert!(scheduler.consistent());
}

#[test]
fn longest_donation_chain_cycle_and_timeout_revocation() {
    let mut scheduler = Scheduler::<(), 8>::new();
    let locks =
        core::array::from_fn::<_, 8, _>(|_| scheduler.register_sync(Config::Mutex).unwrap());
    let tasks = core::array::from_fn::<_, 8, _>(|index| {
        let task = scheduler.create("owner", 24 - index as u8, ()).unwrap();
        assert_eq!(scheduler.dispatch(), Some(task));
        acquire(&mut scheduler, locks[index]);
        if index != 0 {
            pending(
                &mut scheduler,
                locks[index - 1],
                Request::Lock,
                Timeout::Ticks(10 - index as u32),
                0,
            );
            assert_eq!(scheduler.dispatch(), Some(tasks_first(&scheduler)));
        }
        task
    });
    for id in tasks {
        assert_eq!(scheduler.priority(id), Ok(17));
    }
    assert_eq!(
        scheduler.begin_sync(locks[7], Request::Lock, Timeout::Forever, 0),
        Err(Error::Deadlock)
    );
    scheduler.tick(3);
    assert_eq!(scheduler.priority(tasks[0]), Ok(18));
    assert_eq!(scheduler.dispatch(), Some(tasks[7]));
    assert_eq!(scheduler.finish_sync(tasks[7]), Err(Error::Timeout));
    scheduler.unlock_sync(locks[7]).unwrap();
    scheduler.exit_current().unwrap();
    scheduler.dispatch();
    scheduler.cancel_sync(tasks[6]).unwrap();
    assert_eq!(scheduler.priority(tasks[0]), Ok(19));
    assert_eq!(scheduler.dispatch(), Some(tasks[6]));
    assert_eq!(scheduler.finish_sync(tasks[6]), Err(Error::Cancelled));
    assert!(scheduler.consistent());
}

fn tasks_first(scheduler: &Scheduler<(), 8>) -> TaskId {
    scheduler.id(0)
}

#[test]
fn event_consumption_is_ordered_and_completion_latches_bits() {
    let mut scheduler = Scheduler::<(), 3>::new();
    let event = scheduler.register_sync(Config::Event).unwrap();
    let all = Request::Flags {
        mask: 3,
        mode: Match::All,
        clear: true,
    };
    let any = Request::Flags {
        mask: 6,
        mode: Match::Any,
        clear: false,
    };
    let first = scheduler.create("all", 1, ()).unwrap();
    scheduler.dispatch();
    pending(&mut scheduler, event, all, Timeout::Forever, 0);
    scheduler.dispatch();
    let second = scheduler.create("any", 1, ()).unwrap();
    scheduler.dispatch();
    pending(&mut scheduler, event, any, Timeout::Forever, 0);
    scheduler.dispatch();
    scheduler.set_sync(event, 1).unwrap();
    assert_eq!(scheduler.dispatch(), None);
    scheduler.set_sync(event, 3).unwrap();
    assert_eq!(scheduler.event_bits(event), Ok(0));
    assert_eq!(scheduler.dispatch(), Some(first));
    assert_eq!(scheduler.finish_sync(first), Ok(3));
    assert_eq!(
        scheduler.begin_sync(
            event,
            Request::Flags {
                mask: 0,
                mode: Match::Any,
                clear: false
            },
            Timeout::NoWait,
            0
        ),
        Err(Error::InvalidArgument)
    );
    for _ in 0..2 {
        scheduler.set_sync(event, 4).unwrap();
    }
    scheduler.clear_sync(event, 4).unwrap();
    scheduler.exit_current().unwrap();
    assert_eq!(scheduler.dispatch(), Some(second));
    assert_eq!(scheduler.finish_sync(second), Ok(4));
    assert_eq!(scheduler.event_bits(event), Ok(0));
    assert!(scheduler.consistent());
}

#[test]
fn seeded_mixed_operations_against_reference() {
    const SEED: u32 = 0x51af_8dc3;
    let mut rng = SEED;
    let mut scheduler = Scheduler::<(), 2>::new();
    let task = scheduler.create("reference", 1, ()).unwrap();
    let mutex = scheduler.register_sync(Config::Mutex).unwrap();
    let sem = scheduler
        .register_sync(Config::Semaphore { initial: 0, max: 3 })
        .unwrap();
    let event = scheduler.register_sync(Config::Event).unwrap();
    scheduler.dispatch();
    let (mut held, mut count, mut bits, mut now) = (false, 0, 0, u32::MAX - 50);
    for step in 0..100_000 {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        let mask = 1 << ((rng >> 8) & 7);
        let message = || ("seed, step, operation", SEED, step, rng);
        match rng % 9 {
            0 => {
                assert_eq!(
                    scheduler.begin_sync(mutex, Request::Lock, Timeout::NoWait, now),
                    if held {
                        Err(Error::Deadlock)
                    } else {
                        Ok(Begin::Complete(0))
                    },
                    "{:?}",
                    message()
                );
                held = true;
            }
            1 => {
                assert_eq!(
                    scheduler.unlock_sync(mutex),
                    if held { Ok(None) } else { Err(Error::NotOwner) },
                    "{:?}",
                    message()
                );
                held = false;
            }
            2 => {
                assert_eq!(
                    scheduler.give_sync(sem),
                    if count == 3 {
                        Err(Error::Overflow)
                    } else {
                        Ok(())
                    },
                    "{:?}",
                    message()
                );
                count = (count + 1).min(3);
            }
            3 | 4 if count == 0 => {
                pending(&mut scheduler, sem, Request::Take, Timeout::Ticks(1), now);
                if rng & 0x1000 != 0 {
                    assert_eq!(scheduler.dispatch(), None);
                }
                now = now.wrapping_add(1);
                let expected = match (rng >> 16) % 3 {
                    0 => {
                        scheduler.give_sync(sem).unwrap();
                        Ok(0)
                    }
                    1 => {
                        scheduler.cancel_sync(task).unwrap();
                        Err(Error::Cancelled)
                    }
                    _ => Err(Error::Timeout),
                };
                scheduler.tick(now);
                assert_eq!(scheduler.dispatch(), Some(task), "{:?}", message());
                assert_eq!(scheduler.finish_sync(task), expected, "{:?}", message());
            }
            3 | 4 => {
                assert_eq!(
                    scheduler.begin_sync(sem, Request::Take, Timeout::Forever, now),
                    Ok(Begin::Complete(0)),
                    "{:?}",
                    message()
                );
                count -= 1;
            }
            5 => {
                scheduler.set_sync(event, mask).unwrap();
                bits |= mask;
            }
            6 => {
                scheduler.clear_sync(event, mask).unwrap();
                bits &= !mask;
            }
            _ => {
                let matched = bits & mask;
                let clear = rng & 0x100 != 0;
                let request = Request::Flags {
                    mask,
                    mode: Match::Any,
                    clear,
                };
                assert_eq!(
                    scheduler.begin_sync(event, request, Timeout::NoWait, now),
                    if matched == 0 {
                        Err(Error::WouldBlock)
                    } else {
                        Ok(Begin::Complete(matched))
                    },
                    "{:?}",
                    message()
                );
                if clear {
                    bits &= !matched;
                }
            }
        }
        assert!(scheduler.consistent(), "{:?}", message());
        assert_eq!(scheduler.event_bits(event), Ok(bits), "{:?}", message());
        assert!(
            matches!(scheduler.sync.objects[usize::from(sem.0)], Entry::Semaphore { count: actual, .. } if actual == count),
            "{:?}",
            message()
        );
        assert_eq!(
            scheduler.owner(mutex),
            held.then_some(task),
            "{:?}",
            message()
        );
    }
}

#[test]
fn donating_to_a_blocked_owner_changes_semaphore_selection() {
    let mut scheduler = Scheduler::<(), 3>::new();
    let lock = scheduler.register_sync(Config::Mutex).unwrap();
    let sem = scheduler
        .register_sync(Config::Semaphore { initial: 0, max: 1 })
        .unwrap();

    let other = scheduler.create("first semaphore waiter", 5, ()).unwrap();
    scheduler.dispatch();
    pending(&mut scheduler, sem, Request::Take, Timeout::Forever, 0);
    scheduler.dispatch();

    let owner = scheduler.create("owner", 20, ()).unwrap();
    scheduler.dispatch();
    acquire(&mut scheduler, lock);
    pending(&mut scheduler, sem, Request::Take, Timeout::Forever, 0);
    scheduler.dispatch();

    let high = scheduler.create("donor", 1, ()).unwrap();
    scheduler.dispatch();
    pending(&mut scheduler, lock, Request::Lock, Timeout::Forever, 0);
    scheduler.dispatch();
    scheduler.give_sync(sem).unwrap();
    assert_eq!(scheduler.dispatch(), Some(owner));
    assert_eq!(scheduler.finish_sync(owner), Ok(0));
    assert_eq!(scheduler.priority(owner), Ok(1));
    scheduler.unlock_sync(lock).unwrap();
    assert_eq!(scheduler.dispatch(), Some(high));
    assert_eq!(scheduler.finish_sync(high), Ok(0));
    assert_eq!(scheduler.get(other).unwrap().state(), State::Blocked);
    assert!(scheduler.consistent());
}
