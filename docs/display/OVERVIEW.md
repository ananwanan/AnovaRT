# Display subsystem

The allocation-free display API lives in `anova_device::display`.
`Display<C>` moves through Uninitialized, Initializing, Ready, Sleeping,
and Faulted. The controller supplies optional identification, address
window and pixel writes, orientation, power transitions and rollback.
Initial failure requires successful deinitialization before retry.
Transfer failures preserve the current mode when the controller can
guarantee safe reuse. A fault quarantines the registry driver and claims
when safety cannot be established.

`Rgb565` wraps a native halfword with RGB888 conversion, RGB/BGR channel
swap and explicit high-byte-first packing. The controller adapts channel
order to the panel. The transport packs pixels according to its electrical
width. Its command and associated data, read or pixel phase form a single
bus operation. The controller reserves the bus for any longer sequence
that its protocol requires. Absolute wrap-safe deadlines apply to each
operation, and a return ends borrowed slice access.

Logical dimensions follow the four rotations. Fill and drawing clip to
the viewport. Strict pixel writes require an in-bounds rectangle and an
exact slice length. Static bitmaps retain their original row stride when
clipped. Drawing supports pixels, lines, outlined and filled rectangles,
and ASCII text. A 32 × 32 black-and-white cat occupies 2,048 bytes of
read-only RGB565 storage. Solid fills stream repeated colors. Other
drawing uses small bounded slices without a framebuffer.

A device advertises `DeviceCapabilities::DISPLAY` and exposes the
object-safe `DisplayDevice` interface. `Service::with_display` checks the
handle, temporarily loans the driver, and restores it after the operation.
Concurrent access to that driver returns Busy while the loan is active.
Backend bus ownership follows M10 if applicable.

The firmware runs a software panel through this same path as the M7
scheduler runs the touch worker. It leaves LCD and touch pins untouched
until the installed module is verified. See the
[display plan](PLAN.md), [hardware evidence](HARDWARE.md), and
[validation worksheet](../validation/M11-hardware-template.md).

The model uses a two-message M7 queue for the lifetime of the boot image.
The registry entries release their temporary claims during cleanup. The
queue slots stay reserved until reset, as with the other M7 queues.
