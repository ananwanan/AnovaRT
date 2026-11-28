# M5 Elite ME V6 hardware procedure

Record the exact commit, exit codes, ELF SHA-256, probe and tool versions, clock,
heap profile, UART transcript, optional SWD snapshot and standalone observations.
Use the confirmed board routes and 115200 8N1 on USART1. Verify that M1
reports the requested HCLK. An HSE fallback is a failed HSE profile.

**SWD download overwrites Flash. Obtain operator approval before running any
download.** The ordinary Cargo build aliases use HSI and do not drive USART1
unless the operator adds the confirmed pin-routing feature.

## Build and run a board profile

Open the serial capture before resetting or downloading. On PowerShell:

```powershell
$features = 'm5,confirmed-usart1,m5-test-wrap'
$dir = 'target/m5-board'
cargo build --locked --release --target thumbv7m-none-eabi -p anova-firmware --features $features --target-dir $dir
$elf = "$dir/thumbv7m-none-eabi/release/anova-firmware"
python scripts/check_m5_elf.py $elf
Get-FileHash $elf -Algorithm SHA256
probe-rs download --chip STM32F103ZETx --protocol swd --speed 100 --verify --reset $elf
```

Repeat with `heap-tlsf`, `confirmed-hse-8mhz` and both added to the feature
list, using separate target directories. Pass `--heap-bytes 12288` to the
ELF check for TLSF. The wrap flag starts the delivered counter at
u32::MAX−3. For the normal initial count use the build without that flag.
Allow several minutes per HSI stress run before diagnosing missing output.

## Expected observations

| Check | Expected outcome |
|---|---|
| A, B, C | The CPU-bound workers never yield during the first phase. Only the high-priority controller runs while it remains runnable. Both workers make progress in initial FIFO order at the five-tick boundary. The controller wakes and preempts them before their next rotation. |
| D, F, H | Timed wakes at 3 and 7 ticks are ordered, Idle runs between wakes, and the initial deadline crosses u32 wrap in the wrap image. The expected recorded delay windows are 3–4 and 7–8 ticks. |
| E | Software-pended DMA1 Channel 2 wakes the blocked controller and dispatches it while SysTick is stopped. No DMA transfer or board pin is configured for the stimulus. |
| G | Task return retires its PSP. Reusing a reaped stack makes a new ID and immediately dispatches the higher-priority replacement. The old ID is rejected. |
| I | The image reports at least 1,000,000 switches over the stress phase with checked register patterns and alignment padding, queue consistency, MSP/PSP bounds, stack guards, pool and heap exercise, and no panic or fault. |
| J | Flash verify and reset reach the complete workload in each of the four clock/heap combinations. Repeat with the physical RESET button, then disconnect SWD and power-cycle the board. Observe the completion heartbeat. Capture USART1 independently of SWD for standalone evidence if possible. |

Expected serial output includes `[M5] HCLK=...`, seven `[M5 PERF]` rows
with sample counts, and `[M5 PASS] switches=...` and
`[M5 PASS] stack peaks workers=...`. DS0/PB5 begins a steady 500 ms on/off
heartbeat after the checks finish. At a debugger-attached observation,
`M5_COMPLETE` is 0x4d355041, `M5_REJECTED_CONTEXT` is zero, and
`M2_FAULT_RECORD` is empty. Addresses can be obtained with `llvm-nm -S $elf`.
An SWD connection that fails while the core sleeps can require reset
recovery. Capture UART before using any reset-based recovery.

## Measurement

DWT is probed before use. No UART is written during the timed workload.
The seven rows are the first 64 samples at most per metric. The
fixture samples PendSV periodically after a worker resumes. The
assembly interval runs from the entry checkpoint to the PSP restore
checkpoint and excludes exception entry and return. Select measures
the portable dispatch plus the adjacent validation bookkeeping.
Ready starts at the watched task's published ready state, IRQ-wake at
the Rust IRQ entry, and Idle at the selector checkpoint for Idle→task.
Arrival checkpoints are the first reporting calls after the wait
returns. SysTick covers the Rust body through the scheduling update.
Transaction covers the masked scheduler update through the optional
PendSV request and excludes mask/unmask instruction overhead.
Wrapping subtraction handles one DWT wrap if the elapsed interval is
less than one full counter period. Values include instrumentation and
any preemption permitted at the measurement point. Integer mean is
truncated and percentiles use nearest rank. Treat small-sample
percentiles as descriptions of those samples.

Record Flash, .data, .bss, stack reservations, heap/pool reservations,
TCB/scheduler bytes and measured watermarks. Application stacks and
diagnostic buffers are already included in static SRAM. The controller
watermark is sampled while blocked before final report formatting.
Cycle results characterize this board and build. A response-time budget
and worst-case analysis are separate from these measurements.
