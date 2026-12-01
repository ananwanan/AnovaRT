# M11 board acceptance worksheet

Board, PCB revision, MCU and module markings:

Module schematic, datasheet revisions, connector continuity and module photos:

Commit, profile, tool versions, ELF path and SHA-256:

Serial port, SWD speed, run date and evidence path:

Use [the V6 hardware identification](../display/HARDWARE.md) to confirm
the installed module, voltage, controller IDs, dimensions, timing, color
order, reset and backlight behavior before trying a physical binder.
Keep the currently unverified LCD and touch routes untouched. Use the
pin-safe diagnostic for scheduler, registry and queue measurements.

## Build, Flash and capture

The following build aliases have the paired runner aliases
`cargo m11-hsi-console-no-heap-run`, `cargo m11-hsi-console-run`,
`cargo m11-board-no-heap-run` and `cargo m11-board-run`. Each runner
overwrites Flash and uses the repository SWD runner with verification.

```powershell
cargo m11-hsi-console-no-heap-build
cargo m11-hsi-console-build
cargo m11-board-no-heap-build
cargo m11-board-build
probe-rs list
probe-rs read b32 0xE000ED00 1 --chip STM32F103ZETx --protocol swd --speed 950
```

After confirming the chip, USART1 port and Flash overwrite, capture each
profile. Replace COM5 and 950 with confirmed values when the bench differs.
The script hashes the ELF, verifies Flash, opens USART1 at 115200 8N1,
resets via SWD and captures the diagnostic summary and post-run CPUID.

```powershell
$profiles = 'hsi-no-heap', 'hsi-tlsf', 'hse-no-heap', 'hse-tlsf'
foreach ($profile in $profiles) {
    ./scripts/validation/m9-hardware.ps1 -Workload m11 -Profile $profile -Port COM5 -SwdSpeed 950 -TimeoutSeconds 30 -OutputDirectory target/m11/evidence -AuthorizeFlash
}
```

Add `-FullRegression` to keep capturing through the million-message M7
queue stress test and the M8 registry and console workload. Use a longer
timeout and keep any other serial terminal disconnected during capture.

For a debugger session, build the selected image, then attach using
`probe-rs attach --chip STM32F103ZETx --protocol swd --speed 950 --no-catch-reset target/m11/hsi-no-heap/thumbv7m-none-eabi/release/anova-firmware`.
Use the matching ELF for all symbols and record the exact command.

## UART interpretation

Expected diagnostic format. This illustrates the protocol. Copy actual
values from the run directory into an evidence record.

```text
[M11] START software diagnostics
[M11] CLOCK <hclk> Hz HEAP=<none|TLSF>
[M11] MEMORY heap-reserved=<bytes> framebuffer=0 touch-queue-capacity=2
[M11] LCD PROBE BLOCKED installed module identity
[M11] TOUCH PROBE BLOCKED installed module identity
[M11] LCD DMA BLOCKED physical transport unavailable
[M11] TOUCH CALIBRATION MODEL PASS ...
[M11] DISPLAY MODEL PASS ...
[M11] TOUCH M7 IPC PASS ...
[M11] DEVICE REGISTRY PASS ...
[M11] CONCURRENCY PASS ...
[M11] STACK controller-PSP=<bytes> worker-PSP=<bytes> MSP=<bytes>
[M11] SUMMARY BLOCKED software=PASS physical=BLOCKED visual=PENDING
```

PASS records the named successful check. FAIL records a failed check.
BLOCKED records a missing dependency or module identity. PENDING
requires observation. Mark SKIP only with a controller-specific reason.
An M11 milestone pass requires evidence for every mandatory check below
and completion of M10.

## Physical LCD

- [ ] Record module controller, ID response or alternative identity, dimensions, electrical interface and pin mapping.
- [ ] Verify backlight and reset handling, initialization, display off, sleep and wake.
- [ ] Observe red, green, blue, white, black, yellow, cyan and magenta over the full screen. Confirm channel order and RGB565 packing.
- [ ] Observe individual pixels, horizontal/vertical/diagonal lines, outlines and fills, ASCII labels, and the pixel cat bitmap.
- [ ] Observe a partial refresh while adjacent content stays intact. Test zero-sized and clipped drawing and all four orientations.

## Physical touch

- [ ] Confirm touch controller, bus, voltage, IRQ and control pins. Verify raw samples and invalid sample rejection.
- [ ] Complete the five-target calibration and record held-out and edge error; test every display orientation.
- [ ] Capture ordered Down, Move and Up, rapid taps, drawn trajectories, queue pressure and recovery after overflow.
- [ ] Check interrupt acknowledgement and task-level I/O, or confirm a paced polling cadence. Capture latency with a defined reference point.

## DMA, device model and kernel

- [ ] Check registered names, capabilities, open/close, stale handles, Busy, resource conflicts, initialization rollback and recovery.
- [ ] Verify applicable DMA completion, timeout, cancellation, stop and buffer lifetime. Record the reason for any inapplicable check.
- [ ] Verify shared arbitration, priority inheritance when applicable, and task preemption during real display refresh.
- [ ] Check UART, DS0 heartbeat and the existing scheduler Idle/WFI policy. Confirm no deadlock, Panic, HardFault or memory corruption.
- [ ] Measure init, full fill, 32 × 32 fill, bitmap, polling and DMA throughput, touch sampling/delivery, IRQ and scheduler latency.
- [ ] Record cycle or time units, min/mean/max and sample count, clocks, bus speed, dimensions, transfer sizes and failures.
- [ ] For all four profiles record Flash and SRAM, heap statistics, MSP/PSP high-water readings, canary integrity and free margin.

## Reliability and regression

- [ ] Connect to SWD twenty consecutive times and verify five consecutive Flash programs.
- [ ] Repeat physical RESET and cold boot five times each. Verify operation with ST-Link disconnected.
- [ ] Run sixty minutes with repeated display updates and touch operations. Retain UART and visual evidence.
- [ ] Repeat applicable M0–M10 board regressions, including million-switch stress, Tick wrap, DMA cleanup, SPI2 and I2C1 recovery.
- [ ] Capture logs, report every unrun check and resolve or document each failure.
