# Device model overview

The portable [anova-device](../../drivers/core) crate owns device metadata
and driver values inline. Its fixed arrays use core types and compile on
the host without the kernel, HAL, BSP or allocator. A firmware selects a
driver type, typically an enum of the board's supported drivers, and
supplies the registry access policy. The Elite ME V6 validation image uses
eight devices and 32 resource claim records. The resource array is part
of the registry size. There are no new background tasks or runtime
allocation dependencies.

Code flows from the application through the registry and capability
traits to a BSP adapter and the existing HAL. The BSP owns device names,
pin bindings, hardware resource keys and polarity. The firmware owns the
privileged, single-core access policy.

## Concurrent access

On Cortex-M3, short PRIMASK sections reserve resources, validate metadata
and move one driver out of its slot. A callback executes after the
previous interrupt mask has been restored. Completion returns the driver
in a second PRIMASK section and commits the resulting state. A competing
operation on a loaned device returns Busy. The same rule applies to
callback reentry, I/O versus close or unregister, and concurrent
initialization. Other slots remain accessible. There is one metadata
section at a time and no driver lock is acquired under it. The board
routes ordinary console output through the single USART device after
handoff. See [resource ownership](RESOURCE.md).

The adapter rejects Handler Mode, PRIMASK and BASEPRI callers before
accessing the table. A callback may be preempted. Registry reservations
never wait for another owner and provide no lock donation or waiter queue. A
high-priority caller can observe Busy until a preempted owner resumes.
It should return or sleep using the scheduler between bounded retries.
Drivers must complete bounded callbacks, including rollback, and must
return before terminating the task. NMI and fault diagnostics use their
existing terminal-only path.

The scheduled SPI2 and I2C1 facade adds an M6 priority-inheritance lock
before invoking the service. DMA wait notifications use scheduler events
while the driver is loaned and registry metadata is accessible to other
tasks. The callback has a bounded wrapping deadline and returns only after
DMA cleanup, with resource quarantine on an uncertain stop.

## Complexity

Let D be the board device count (8), R the claim capacity (32), and K
the request count (at most R). Name lookup, registration and enumeration
take O(D); ID, state and capability queries, open, close and I/O metadata
take O(1). Enumeration returns owned values. Resource lookup and release
take O(R); a transaction checks O(K * R + K²) pairs and commits in O(R).
Releasing all claims on successful deinit or rollback takes O(R).
Device callback time is separate. See the [bench procedure](../validation/M8-hardware-template.md)
for observed-time requirements.
