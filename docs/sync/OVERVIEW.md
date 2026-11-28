# Synchronization

M6 extends the M5 fixed-priority scheduler on the Elite ME V6. The portable
policy lives in `anova_kernel::task::scheduler::sync`. The firmware's
`m6::runtime::sync` module supplies the Cortex-M task and IRQ APIs. Both M5
and M6 use the same task table, Tick, PRIMASK transactions, SVC, PendSV and
Idle WFI. M6 selects its own validation entry with the `m6` feature.

## API

Initialize static mutexes with `Mutex::new`. Create semaphores and event
groups once and copy their runtime handles to the tasks or IRQ handlers
that need them. For example, in the firmware crate:

```rust
use crate::m6::runtime::sync::{EventFlags, Mutex, Semaphore, Timeout};

static COUNT: Mutex<u32> = Mutex::new(0);

fn example() {
    *COUNT.lock_timeout(Timeout::Ticks(2)).unwrap() += 1;

    let slots = Semaphore::new(2, 3).unwrap();
    slots.take(Timeout::NoWait).unwrap();
    slots.give().unwrap();

    let flags = EventFlags::new().unwrap();
    flags.set(0b11).unwrap();
    assert_eq!(flags.wait_all(0b11, true, Timeout::NoWait), Ok(0b11));
}
```

`Mutex::lock()` waits indefinitely, and `try_lock()` attempts once.
A binary semaphore uses a maximum count of one. For counting operations,
a give at maximum returns `Overflow`. Zero initial count is valid and
zero maximum is invalid. The event wait mask must be nonzero. Setting or
clearing a zero mask leaves the group unchanged. Any returns the present
intersection, and All returns the full requested mask. Repeated set
coalesces as a bitwise OR. Use `give_from_isr` and `set_from_isr` in
ordinary configurable external IRQs. The runtime rejects IRQ-context
lock, unlock, take, wait, normal set, normal give, clear and get. NMI and
terminal handlers are excluded from all runtime transactions.

All acquisition APIs require a current normal task and clear PRIMASK,
BASEPRI and FAULTMASK, including immediate attempts. The guard destructor
and Thread-mode notifications can run while masked. They pend dispatch
when needed, and the enclosing mask still governs when the task switches.

## State and linearization

The registry provides 16 permanent slots shared by all primitive types.
There is no unregister or reset operation. Static mutex storage must be
borrowed for the entire program. Semaphore and event handles can be
copied or discarded while the registry entries remain resident. Forged or
cross-scheduler handles are outside the portable policy's contract.
Slot exhaustion is reported as `CapacityExceeded`.

Each task slot stores at most one pending operation and one completion
mailbox. A bounded FIFO of task-slot indices records registration order.
Selection scans in FIFO order and chooses the lowest effective priority
number, keeping the earliest equally urgent match. A generation-tagged
ID accompanies each wait; manual wake cannot consume a sync wait.
Publication under PRIMASK combines condition check, wait registration
and M5's pending block. The scheduler sees a pending block or a committed
blocked task, and completion handles either state. PendSV is requested
after the mutable scheduler borrow ends. The pending caller collects its
result only after resuming on its PSP.

A grant, cancellation or expiry linearizes when the transaction removes
the wait and publishes its result. The ISR or SysTick transaction that
runs first wins if both are pending at a deadline. A late notification
can affect the object or another waiter but cannot reopen a completed
request. Cancellation returns `Cancelled` only for a pending operation.
A committed direct grant already belongs to the recipient and cannot
be revoked. The runtime has no asynchronous task destruction. It rejects
exit with a pending or uncollected result or ownership of a mutex. A
stale task generation cannot cancel a replacement task.

`Ticks(0)` and `NoWait` are equivalent. Finite waits accept at most
`i32::MAX` delivered ticks and use a wrapping deadline plus a signed
difference to test expiry. The deadline is constructed once. With
interrupts masked, hardware can coalesce SysTick events. Timeouts measure
delivered ticks.

## Object semantics

- **Mutex.** Transactional ownership transfer prevents barging. Recursive
  acquisition and a cycle in the wait-for graph return `Deadlock`.
  Unlock by another task returns `NotOwner`. The static, non-`Send` and
  non-`Sync` guard is the only safe firmware route to protected data.
  Its destructor releases ownership. Forgetting it permanently retains
  ownership in that task. Returning from the task with such ownership
  triggers a terminal diagnostic. Panic abort stops normal dispatch and
  does not unwind guards or claim the guarded data is consistent.
- **Semaphore.** A give chooses one pending waiter and commits its permit.
  If there is no waiter, the count increases by one up to the configured
  maximum. A task consuming a committed grant never decrements the shared
  count again. Permits already granted are independent of the available
  count. Semaphore waits do not create donation edges.
- **Event flags.** Set evaluates waiters in effective priority/FIFO order
  against the evolving bitset. An auto-clearing match consumes its matched
  bits before the next selection. Retaining matches can wake multiple
  tasks. The returned mask is latched, so a later clear leaves it intact.

## Priority inheritance and bounds

The configured priority is retained separately from the priority used by
ready FIFOs, the bitmap, preemption and waiter selection. Each blocked
mutex acquisition contributes an edge from its waiter to the current
owner. All priorities start at base during a rebuild. At most N full
passes propagate the minimum along the wait-for edges. Removing an edge
on timeout, cancellation or unlock recomputes all remaining donations.
This handles owners with several locks and owners that are themselves
waiting. Before adding an edge, follow at most N links and reject a
cycle. With eight slots the longest possible acyclic chain has seven
edges.

A ready task that changes priority joins the tail of its new FIFO. Tasks
migrating from the same old FIFO append in their previous order. Existing
entries retain their positions. The migration preserves remaining
quantum; normal unblock still restores five ticks. Running-task priority
changes participate immediately in the existing PendSV decision.

Each FIFO selection/removal is O(N). A set or deadline transaction can
complete up to N waiters, so its queue work is O(N²). Priority propagation
and ready migration are each O(N²), plus the fixed 31-queue traversal.
The eight-slot runtime therefore bounds propagation at 64 edge visits and
migration at eight removals of at most eight steps each. Exit and
registration scan at most 16 object entries. No RAM is allocated per
waiter outside the fixed arrays. The linked report provides target
sizes. Priority inheritance reduces priority inversion under these
rules. Measured cycle maxima describe the observations.

M7 can reuse the scheduler's transaction, TaskId generation, completion
and deadline model. M6 adds no IPC channels or software timers.
