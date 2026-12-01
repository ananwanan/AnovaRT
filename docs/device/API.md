# Device API

| Type or operation | Contract |
| --- | --- |
| DeviceName | One to 16 lowercase ASCII letters, digits, underscores or hyphens. Comparison is exact. Names are unique among registered devices. |
| DeviceId | Private slot and 32-bit registration generation. Unregister invalidates it. An exhausted slot retires. Use IDs only with the registry that issued them. |
| DeviceHandle | Private DeviceId and 32-bit exclusive-open sequence. A successful close or quarantine invalidates it. An exhausted open sequence requires deinit, unregister and a new registration. Tokens may be copied and shared cooperatively within one registry. They provide staleness checks for trusted tasks. |
| Registry | Register and unregister owned drivers, look up ID or name, query snapshots, enumerate, and inspect claim use. Use Access to serialize direct registry operations. Iteration is bounded by fixed capacity. |
| Service | Uses Access to implement init, open, close, deinit and capability operations. Access must point to one stable registry and allow completion after a successful reservation. |
| CharacterDevice | Read or write may be partial. The returned count is at most the supplied length. Empty buffers yield zero after handle and capability validation. The UART reads at most one byte and returns WouldBlock if RX is empty. Each write submits at most one byte with the HAL's 50,000-iteration poll limit. Timeout reports poll exhaustion. RX errors return Io. |
| OutputPin | Requests a physical logic level. DS0 is active-low, so set_high(true) extinguishes it. |
| SpiBus | One select-to-release exchange using the client's absolute tick deadline. The scheduled V6 endpoint supports up to 260 bytes per transaction. Equal TX/RX lengths are required when both slices are present. |
| I2cBus | One 7-bit write/read with repeated START when both phases exist. The scheduled V6 endpoint supports up to 260 bytes per phase and returns Nack or ArbitrationLost for those conditions. |
| DisplayDevice | `Service::with_display` holds one validated display loan across the callback. Drawing uses bounded RGB565 windows and an absolute deadline. |
| TouchDevice | `Service::read_touch` accepts a nonblocking or finite tick budget. Independent touch production can wake the reader while it holds a device loan. |

The firmware adapter allows privileged Thread Mode with interrupts
enabled. All opens are exclusive. A second open returns ResourceBusy.
I/O validates the open sequence, then holds a per-device loan until the
driver returns. An operation on that device during the loan returns Busy.
An unsupported capability returns Unsupported. String output has the
same partial-write contract as byte output and counts UTF-8 bytes. A
caller that needs complete output can advance a byte slice by the returned
count. Callbacks must use bounded operations and preserve the surrounding
execution context.

## Lifecycle

| Operation | Initial state | Success | Failure |
| --- | --- | --- | --- |
| Register | Vacant slot | Registered, no claims | Name or slot error, unchanged |
| Init | Registered | Initialized, all claims held | Claim failure leaves Registered. Driver failure invokes deinit for rollback. Successful cleanup releases claims and restores Registered. |
| Open | Initialized | Opened, fresh handle | Calls close to undo partial open. Successful rollback returns to Initialized. |
| Read, write, set level | Opened with current handle | Opened | Ordinary errors preserve the open. Faulted quarantines the device. |
| Close | Opened with current handle | Initialized, handle invalid | Quarantine and invalidate handle. |
| Deinit | Initialized | Registered, release claims | Quarantine and retain claims. |
| Unregister | Registered | Vacant or retired slot, return driver | Refuse initialized, open, faulted or borrowed entries. |

Opening a Registered device returns NotInitialized. Other disallowed
lifecycle transitions return InvalidState or Faulted, as applicable.
During init, open, close and deinit the snapshot may show a transitional
state. In the event of uncertain hardware cleanup, Faulted retains all
claims and requires reset and investigation. Resource release after
successful cleanup is an internal infallible removal by owner in the
same registry section. Standalone single-resource release rejects a
mismatched owner. If a host unwinds through a driver callback, its slot
remains borrowed with its reservations intact. The target panic path
terminates execution.

Future capabilities can follow the existing narrow optional traits and
capability bits. InputPin, AdcDevice, PwmDevice,
BlockDevice and NetworkDevice will need their own
buffering, timing, ownership and context contracts.

The scheduled bus facade acquires a priority-inheritance lock before using
these capability methods. Cancellation and timeout return the service loan.
An indeterminate DMA stop returns Faulted and retains the claims as for
other device faults. See [bus ownership and timeouts](../buses/OVERVIEW.md).
