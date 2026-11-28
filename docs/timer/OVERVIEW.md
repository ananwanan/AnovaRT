# Software timers

The portable `task::scheduler::timer::Manager` owns sixteen static
timer slots. The Cortex-M3 adapter drives them from the delivered 1 kHz
SysTick. Timer handles carry a generation, and a slot retires at generation
exhaustion. Handles are scoped to their issuing manager.

```rust,ignore
use runtime::m7::{self, Mode, TimerId};

fn on_timer(id: TimerId) {
    m7::stop_timer(id).unwrap();
}

let timer = m7::create_timer(250, Mode::Periodic, on_timer)?;
m7::start_timer(timer)?;
```

| State | Meaning |
|---|---|
| Unallocated | Slot holds no timer. Queries using an old handle return `InvalidHandle`. |
| Inactive | No deadline, pending event or callback in flight. |
| Active | A future deadline is armed. |
| Pending | An unclaimed expiry is latched. A periodic timer retains its next deadline. |
| Executing | The service task owns a single-use callback claim. A periodic timer can also hold a later pending expiry. |

Create returns an inactive timer. Start requires inactivity. Restart
clears any unclaimed event and arms a fresh deadline. Set period changes
the stored period and rearms a timer that is armed or pending. An
inactive timer stores the period for its next start. Stop clears the
deadline and any unclaimed event. Destroy discards both and frees the
slot. Destroy returns `Busy` while a claim is executing. Stop, restart
and period changes may run during a callback and affect future work.
A claimed callback remains committed. `timer_active` reports whether
a future deadline is armed, including while an earlier expiry is pending.

Periods range from 1 through `i32::MAX` delivered ticks. At a periodic
expiry, the next deadline advances from the previous phase by enough
whole periods to be strictly in the future. This uses one wrapping
subtraction and one remainder. Each slot retains the oldest unclaimed
expiry and coalesces later expirations until it is claimed. A busy
callback may leave one additional pending event. Tick resolution is one
millisecond. Interrupt masking can coalesce hardware ticks, and dispatch
latency depends on pending callbacks, preemption and callback duration.

## Service task

Priority zero is reserved in the M7 runtime. The service uses one of the
existing eight TCB slots and a dedicated 1,024-byte aligned PSP stack.
It checks for a claim and registers an external wait in one scheduler
transaction. SysTick updates the timer table and wakes the sleeping
service in that same serialized runtime. When Idle is selected, it
continues to use the M5 WFI path. The service examines pending slots
in rotating order and sleeps for one delivered tick after each callback.
This gives other tasks dispatch opportunities and prevents a frequent
timer from repeatedly overtaking older pending slots.

A callback runs in Thread Mode with the scheduler borrow released and
configurable interrupts enabled. It must return in bounded time. The
adapter rejects IPC and M6 wait timeouts that could block, and rejects
nonzero sleeps from the service. A callback can make immediate IPC and
synchronization attempts, publish M6 signals, and operate on timers.
Callback CPU time remains an application responsibility. Arbitrary
callback code can still consume CPU or hold a lock, so the scheduling
policy alone supplies no application-wide worst-case latency guarantee.

Create, SysTick scan and claim are O(16). On one Tick at most sixteen
slots advance a deadline and latch one event each. Start, stop, restart,
set period and destroy are O(1). A service wake is O(1) through the
scheduler. The M7 measurement build may also update up to sixteen
timestamp slots in the Tick transaction. Callbacks and UART output
execute outside this transaction.
