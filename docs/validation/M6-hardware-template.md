# M6 Elite ME V6 hardware acceptance

Use the confirmed Elite ME V6 STM32F103ZET6 routes, BOOT0 low,
USART1 115200 8N1 and ST-Link/SWD. Record the commit, date (with timezone),
tool versions, expected and observed results, exit codes and ELF SHA-256
for every row. Capture UART before reset or download. Keep raw logs and
hashes. Label an operator report as maintainer-reported evidence.

**Downloading overwrites Flash. Obtain operator permission and agree
on the backup first.** Keep the binary backup local. For an approved
full Flash backup with probe-rs 0.32.0:

```powershell
$probe = @('--chip','STM32F103ZETx','--protocol','swd','--speed','100')
New-Item -ItemType Directory -Force target/m6-evidence | Out-Null
probe-rs read @probe --format binary --output target/m6-evidence/flash-before.bin b32 0x08000000 131072
if ($LASTEXITCODE -ne 0 -or (Get-Item target/m6-evidence/flash-before.bin).Length -ne 524288) {
    throw 'Flash backup failed'
}
Get-FileHash target/m6-evidence/flash-before.bin -Algorithm SHA256
```

## Clock and allocator matrix

| Profile | Build command | ELF profile folder | Heap bytes |
|---|---|---|---:|
| HSI 8 MHz, No Heap | `cargo m6-hsi-console-no-heap-build` | `m6-hsi-console-no-heap` | 0 |
| HSI 8 MHz, TLSF | `cargo m6-hsi-console-build` | `m6-hsi-console` | 12288 |
| HSE/PLL 72 MHz, No Heap | `cargo m6-board-no-heap-build` | `m6-board-no-heap` | 0 |
| HSE/PLL 72 MHz, TLSF | `cargo m6-board-build` | `m6-board` | 12288 |
| Forced Tick wrap | `cargo m6-wrap-build` | `m6-wrap` | 0 |

Run the serial capture in a separate PowerShell session before flashing.
Replace COM5 with the board's actual UART adapter if it differs. Use one
capture per run and leave it open until PASS or until the timeout or
fault is recorded.

```powershell
$uart = [System.IO.Ports.SerialPort]::new('COM5', 115200, 'None', 8, 'One')
$log = 'target/m6-evidence/uart-hsi-no-heap.log'
$uart.Open()
try {
    while ($true) {
        $data = $uart.ReadExisting()
        if ($data.Length -gt 0) {
            [System.IO.File]::AppendAllText((Join-Path (Get-Location) $log), $data)
            [Console]::Write($data)
        }
        Start-Sleep -Milliseconds 50
    }
}
finally { $uart.Dispose() }
```

After building the selected profile and opening a separate serial capture,
verify and program that exact ELF. Set `$profile` and `$heapBytes` for
each row above.

```powershell
$profile = 'm6-hsi-console-no-heap'
$heapBytes = 0
$elf = "target/$profile/thumbv7m-none-eabi/release/anova-firmware"
python scripts/check_m6_elf.py $elf --heap-bytes $heapBytes
if ($LASTEXITCODE -ne 0) { throw 'ELF check failed' }
Get-FileHash $elf -Algorithm SHA256
probe-rs download @probe --verify --reset $elf
if ($LASTEXITCODE -ne 0) { throw 'Flash/Verify failed' }
```

Expected: the requested HCLK and TLSF setting, DWT available, completed
stages, one million committed semaphore handoffs, protected counter check,
task/MSP/Idle high-water marks, performance lines and `[M6] PASS`. DS0
begins a 500 ms heartbeat after completion. The default no-console
profiles also publish `0x4d365041` to `M6_STATUS`. Locate the linked
address for a read-only SWD check:

```powershell
llvm-nm $elf | Select-String ' M6_STATUS$'
probe-rs read @probe b32 0xE000ED00 1
```

Use the address emitted by `llvm-nm` in place of CPUID's address to read
the completion word. A small stage value identifies the last stage that
started. Save panic/fault output and SWD errors before retrying.

| Stage | Runtime checks |
|---|---|
| 14 (run first) | Delivered-Tick expiry, Idle wake and wrap in the forced profile |
| 1, 3 | Guard drop, recursive and nonblocking errors, ownership exit check, timeout and donation removal |
| 4 | High/middle/low inversion and chained donation through two locks, including another held mutex |
| 6–8 | Binary/counting limits and external IRQ give while periodic SysTick is stopped |
| 9–12 | Event Any/All, retain/clear, ordered competing waiters and external IRQ set |
| 131, 132 | Pend SysTick and IRQ together with opposite priorities to force both deadline orders |
| 15 | Cancellation, duplicate cancellation, return and reap |
| 16 | 500,000 request/reply pairs, checking that the receiver is blocked before each of the two grants |
| 17 | Generation rejection, pool/TLSF recovery, scheduler and PSP/MSP/Idle guards |

## Repetition and physical handling

1. With an image already verified, run
   `probe-rs read @probe b32 0xE000ED00 1` 20 consecutive times and record
   all exit codes and CPUID values.
2. Use the approved `probe-rs download @probe --verify --reset $elf`
   command five consecutive times. Save each Verify and boot outcome.
3. Press the physical RESET button five times. For each run, capture the
   boot and reconnect using the CPUID command. A separate
   `probe-rs reset @probe` can supplement physical testing.
4. With BOOT0 still low, cold power-cycle five times and repeat the SWD
   check. Include standalone cold boot with ST-Link disconnected, using
   USART1 independently. Capture the complete workload and PASS before
   reconnecting on the detached run.
5. Record any failed attach, Verify, boot, unexpected panic, timeout,
   missing DWT sample or HCLK fallback. Preserve WFI and the board's SWD
   configuration.

## DWT measurement boundaries

The firmware reports the first 64 samples per populated category with
min/max, integer mean and nearest-rank P50/P95/P99. Read the HCLK from
the same run. PendSV software measurements come from the inherited
assembly trace. Wait registration, donation and ready migration are
included in the masked operation samples; unlock includes selection,
handoff and priority restoration if contended. SysTick includes deadline
handling. IRQ ready latency covers notification through return to the
waiting task, and Idle dispatch uses the shared runtime trace. Operation
and transaction samples include cycle-counter reads. CounterRead samples
estimate the baseline stamp-to-record overhead with PRIMASK held.
MutexBlock includes wait registration and priority propagation.
MutexHandoff includes waiter removal and priority restoration.
Those categories measure complete paths; the component costs inside
those paths have no isolated cycle counts. The running
transaction maximum covers all instrumented transactions, including
scheduler request and PendSV pend, with the PRIMASK entry/restore
instructions outside the measured transaction. The result is an observed
duration and depends on workload and clock. Keep the raw sample counts
to distinguish rare paths from the steady-state workload.
