# M11 touch input

`anova_device::touch` provides allocation-free sampling interfaces,
filtering, coordinate conversion and event delivery primitives. The
board's touch input binding awaits the installed module identity and
electrical evidence. [V6 connector and module evidence](../display/HARDWARE.md)

## Acquisition and delivery

`RawTouchSource::sample` accepts an absolute wrapping tick deadline and
returns `Contact`, `Released` or `Invalid`. Contact includes a pair of
`u16` raw coordinates and optional pressure. Bus errors are returned as
device errors. `SampleFilter` consumes five samples. It requires three
explicit release samples to report release, or three valid contact
inliers to report a median position. It rejects coordinates above the
configured raw limits and enforces configured pressure and per-axis
deviation limits. An invalid sample leaves the contact state unchanged.

A physical integration will run acquisition in a worker with interrupts
enabled. It may wake from a periodic task delay or a verified pen IRQ.
The IRQ should acknowledge its source and wake the worker. The worker
handles the bus transfer, filtering, mapping and event publication. A
worker whose event sink is temporarily full must retry pending delivery
on a later wake, including after the finger has left the screen.

The registry's `TouchDevice` capability reads events via `TouchWait::NoWait`
or `TouchWait::Ticks`. With a finite wait, zero attempts once and the
maximum is `i32::MAX` ticks. The acquisition and publication path is
independent of the event reader's device loan so a blocked reader cannot
hold a resource needed by its producer. The M11 firmware fixture uses the
existing fixed-size M7 queue with two cells. Each event occupies one
32-byte cell and includes a kind, x/y coordinates and a wrapping tick.
[M8 lifecycle](../device/API.md) · [M7 queue operations](../ipc/OVERVIEW.md)

## Contact state and queue pressure

A published Down establishes a contact. Move carries a changed point,
and Up closes the contact with its last point. `TouchEvents` stamps events
with delivered ticks and publishes them in contact order. Tick values wrap
at `u32::MAX`. For short elapsed intervals use a wrapping difference, or
the kernel deadline helper when interpreting a finite wait.

When the queue fills, pending Move samples may coalesce or be discarded.
The producer retains a pending Up for a published Down and retries it
before delivering another Down. An entire gesture can be lost if it both
starts and ends while the queue is saturated and its Down cannot be
published. `TouchEvents::stats` counts failed Move attempts and both edges
of each unannounced gesture as dropped. It counts changed positions
deferred by the minimum Move interval as coalesced. Both counters saturate.

Coordinate mapping uses the same native panel dimensions and orientation
as display drawing. The calibration calculation and its bench procedure
are described in [M11 calibration](CALIBRATION.md).
