# M5 scheduler API and safety

## Policy

M5 reuses the M4 task table, context validation and exclusive static stack
loans. The portable scheduler adds one metadata entry per task and 31
FIFO head/tail pairs, with one shared ready bitmap. An index links each
queued task to its successor. Priority 0 is highest. Priority 31 belongs
to the separate Idle context. Scheduler priorities have no relation to
NVIC priorities.

| Operation | Bound |
|---|---|
| Select highest ready priority, append, pop, return current, mark exit or block, explicit wake | O(1) |
| Create, scan delivered-tick deadlines | O(N), N = 8 in firmware |
| Diagnostic queue consistency scan | O(N + P), P = 31 |
| Storage | O(N + P), no allocation |

A normal task starts Ready with five delivered ticks. Only the dispatch
commit can make a Ready task Running. A preempted task goes to the FIFO
tail with its remaining slice. Quantum expiry reloads the slice and
rotates only if a peer exists. Explicit yield reloads the slice and can
rotate among equal priorities. A blocked task gets a fresh slice on wake.
Strict priority can starve lower priorities indefinitely. Idle owns a
separate PSP and has no task ID, quantum or ordinary lifecycle. There is
no dynamic priority or aging.

| Request | Result |
|---|---|
| create_static | Thread Mode. Returns an exclusive stack loan on failure. A higher-priority creation can preempt before return. |
| yield_now / sleep_ticks(0) | Unmasked ordinary task Thread Mode. Same-priority rotation if a peer exists. |
| sleep_ticks / sleep_ms | Unmasked ordinary task Thread Mode. Nonzero delays are bounded by 2^31−1 delivered ticks. |
| block_current / block_if | Unmasked ordinary task Thread Mode. Explicit wake releases the wait. |
| wake | Thread Mode. Wake a blocked ID or cancel a pending wait. |
| wake_from_isr | Configurable external IRQ. Same wake semantics and immediate PendSV request when needed. |
| current_task / task_priority / state | Thread Mode. Boot and Idle have no ordinary current ID. |
| reap | Thread Mode. A terminated task returns its exclusive stack loan after PSP retirement. |

Wake checks generation before acting. A duplicate wake of a Ready or
Running task and a wake of a Terminated task return InvalidState. Reaped
IDs return UnknownTask. Early wake clears the deadline. Slot generations
that reach u32::MAX permanently retire after reaping.

## Serialization and wait contract

PRIMASK saves and restores its incoming state. Configurable interrupt
handlers and Thread share the runtime through one private UnsafeCell.
The borrow is scoped to the masked transaction. NMI and terminal fault
handlers do not access the scheduler. BASEPRI is left unchanged.
Blocking, sleep, yield and the exit trampoline require PRIMASK,
BASEPRI and FAULTMASK clear on entry.

A wait action remains attached to the physical Running task until
PendSV. A notifier arriving before commit cancels that pending wait.
A notifier arriving after commit removes the task from the blocked set
and adds it to the ready FIFO. This transaction structure also handles
deadline delivery before a pending block commits. PendSV re-evaluates
the latest bitmap and action, so multiple requests can coalesce safely.

For M6, block_if executes a bounded predicate with PRIMASK held. The
predicate runs without a mutable scheduler borrow. Use it to check
the synchronization state and optionally publish registration metadata.
The notifier must update the predicate state before calling wake, using
the same interrupt exclusion. Recheck the predicate after resuming.
Wake on its own has no stored event credit. The predicate must avoid I/O
and allocation and return without blocking or recursively scheduling.

## Cortex-M3

SVC bootstraps from MSP with EXC_RETURN 0xFFFFFFF9. The M4 context bridge
validates the frame and enters privileged Thread/PSP using 0xFFFFFFFD.
PendSV at priority 15 saves R4–R11 and restores the next checked PSP.
The hardware frame contains R0–R3, R12, LR, PC and xPSR, plus optional
alignment padding. MSP holds handler frames. PRIMASK covers dispatch
through the actual PSP write, preventing inspection of a partially
committed handoff. PendSV can only enter with PRIMASK clear. An IRQ
can run after the commit and pend a subsequent re-evaluation.

Idle tests for runnable work while PRIMASK is set, releases the scheduler
borrow and executes DSB/WFI while the mask remains held. A pending enabled
interrupt can end WFI. Restoring PRIMASK lets the handler publish work and
PendSV dispatch it. The firmware keeps SysTick enabled during normal Idle.
The test disables SysTick only while a guaranteed runnable task drives
the software IRQ.

Delivered ticks are spaced at a nominal 1 ms. A debug pause or long
interrupt mask can coalesce periodic exceptions. The count is not a
precision wall clock. Deadline comparisons use signed modular distance
with a half-range bound. Normal scans check every delivered tick.
Canaries and bounds catch some corruption after hardware stack entry.
They cannot provide memory isolation or guarantee detection of every
overwrite.
