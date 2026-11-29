# Bounded IPC

Enable the kernel's `ipc-timers` feature for scheduler IPC and the firmware's
`m7` feature for the Cortex-M3 adapter. A queue accepts a `[u8; 32]` message
by value. An unsuccessful send leaves the caller's copy available. Use an
explicit byte encoding for typed records. Registration reserves a contiguous
portion of the 48-cell static pool. Each of eight possible queues has a
logical capacity from one to sixteen. Queues and M6 objects share the
16-entry synchronization registry. A queue is permanent for the lifetime of
its scheduler and handles must stay with their issuer.

```rust,ignore
use runtime::m7::{Queue, Timeout};

let queue = Queue::new(4)?;
let mut message = [0; 32];
message[..4].copy_from_slice(&42_u32.to_le_bytes());
queue.send(message, Timeout::Ticks(10))?;
let received = queue.receive(Timeout::Forever)?;
assert_eq!(received, message);
```

The adapter also exposes `status`, `try_send`, `try_receive`,
`try_send_from_isr` and `cancel(TaskId)`. A status snapshot contains the
current length and capacity and supplies empty/full predicates. Immediate
attempts report `Full` or `Empty`. Finite waits accept through
`i32::MAX` delivered ticks and a zero-tick wait attempts once. Timing
uses the scheduler's wrapping signed difference.

## Transaction boundaries

A task checks the condition and, if needed, registers a wait in the M6
FIFO under PRIMASK. The adapter restores the prior interrupt state and
returns to the pending caller only after PendSV has resumed it or an
earlier notification has revoked its pending block. The task then
consumes its tagged completion once. No scheduler reference remains
live across the switch.

When a send finds a receiver, publication of the payload in that
receiver's mailbox commits the send. Otherwise insertion into the ring
commits it. A receive removes the oldest buffered item. If a sender is
waiting, the same transaction appends its payload and publishes its
success before restoring interrupts. Other senders therefore see the
space as occupied. Selection uses the current effective priority and
FIFO order within a priority. This includes a mutex owner whose priority
changes while it waits on IPC.

Cancellation and tick expiry remove only a still-registered wait. The
serialized operation that completes it first determines the outcome.
Committed data and completion results survive later cancellation attempts.
Task generations are checked before cancellation. Normal exit requires
the task to consume any completion and release owned mutexes. There is
no forced task deletion; a blocked task can be cancelled, resume, and
exit normally.

## Context and bounds

Thread Mode accepts both immediate and blocking calls. Blocking
operations require unmasked configurable interrupts, BASEPRI and
FAULTMASK. Timer callbacks can use immediate calls. The external-IRQ
adapter accepts only configurable external handlers (IPSR 16 or greater).
A successful wake requests PendSV if required. IRQ code only copies a
fixed-size message and can return full immediately. NMI and terminal
fault handlers cannot enter the adapter.

Ring indexing is O(1), and copying is linear in the fixed payload
size. Each send/receive scans up to eight waiter slots and removes at
most one waiter, with up to eight indices moved. Queue creation scans
eight queue slots and sixteen shared registry slots. Cancellation
removes at most one waiter. A Tick can expire all eight tasks, so the
shared ordered list's removal work is O(tasks squared), plus the M6
priority inheritance recomputation when mutex waiters expire. IPC adds no
new priority inheritance traversal and performs no dynamic allocation.
