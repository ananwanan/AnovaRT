# M8 Elite ME V6 hardware acceptance

Record local date and zone, repository commit, board/probe identity, BOOT0
low, actual clock and heap configuration, and versions of Rust, Cargo,
Python, LLVM and probe-rs. Confirm the 8 MHz crystal for HSE builds and
USART1 wiring on PA9/PA10 for all rows. Use a 3.3 V TTL adapter with a
shared ground and 115200 8N1, no flow control.

**Programming overwrites the board's Flash. Confirm the target, approve
the overwrite explicitly and agree on the backup before downloading.**
Use the [existing Flash backup procedure](M6-hardware-template.md) if a
backup is required.

| Expected clock and heap | Cargo build | Profile folder | Heap bytes |
| --- | --- | --- | ---: |
| HSI 8 MHz, TLSF | `cargo m8-hsi-console-build` | m8-hsi-console | 12288 |
| HSI 8 MHz, No Heap | `cargo m8-hsi-console-no-heap-build` | m8-hsi-console-no-heap | 0 |
| HSE/PLL 72 MHz, TLSF | `cargo m8-board-build` | m8-board | 12288 |
| HSE/PLL 72 MHz, No Heap | `cargo m8-board-no-heap-build` | m8-board-no-heap | 0 |

## Automated run

From the repository root, use PowerShell 7 and select a profile folder
from the table:

```powershell
pwsh -NoProfile -File scripts/test_m8_board.ps1 -Profile m8-board-no-heap -Port COM5
```

The script builds and checks the paired ELFs, records SHA-256, prompts
before programming, opens the UART, runs Verify and sends U at the
echo prompt. Each run has a timestamped folder in `target/m8-evidence`.
Use `-BuildOnly` for local checks or `-CaptureOnly` for a manual reset,
cold boot or detached run on an existing image. UART PASS covers that
boot. Record the separate reliability checks below.

## Manual run

Set the folder and heap bytes for the selected row. Record the build and
ELF check exit codes, ELF path and hash, loaded Flash, .data, .bss and
SRAM totals. Open a separate serial capture before programming.

```powershell
$profile = 'm8-hsi-console-no-heap'
$heapBytes = 0
$baseline = $profile -replace '^m8', 'm7'
$target = 'thumbv7m-none-eabi'
$elf = "target/$profile/$target/release/anova-firmware"
$referenceElf = "target/$baseline/$target/release/anova-firmware"
$probe = @('--chip','STM32F103ZETx','--protocol','swd','--speed','100')
git rev-parse HEAD
cargo "$baseline-build"
if ($LASTEXITCODE -ne 0) { throw 'M7 baseline build failed' }
cargo "$profile-build"
if ($LASTEXITCODE -ne 0) { throw 'M8 build failed' }
python scripts/check_m8_elf.py $elf --baseline $referenceElf --heap-bytes $heapBytes
if ($LASTEXITCODE -ne 0) { throw 'M8 ELF check failed' }
Get-FileHash $elf -Algorithm SHA256
probe-rs list
# After the required approval and with capture already running
probe-rs download @probe --verify --reset $elf
if ($LASTEXITCODE -ne 0) { throw 'M8 Flash/Verify failed' }
```

In a separate Windows PowerShell terminal, select the confirmed COM port
and a unique log filename. The capture sends one byte automatically
when the prompt appears. It leaves the exact echo in the transcript.
M7 stress runs before M8 and may take roughly 24 minutes on HSI based on
the M7 bench record. Continue until the M8 echo result and post-PASS
heartbeat are observed. Stop the capture with Ctrl+C.

```powershell
New-Item -ItemType Directory -Force target/m8-evidence | Out-Null
$log = 'target/m8-evidence/uart-hsi-no-heap-01.log'
$uart = [System.IO.Ports.SerialPort]::new('COM5', 115200, 'None', 8, 'One')
$uart.Handshake = 'None'
$uart.WriteTimeout = 1000
$prompt = 'Send one uppercase U within 120 seconds for echo'
$recent = ''
$sent = $false
$uart.Open()
try {
    while ($true) {
        $data = $uart.ReadExisting()
        if ($data.Length) {
            [Console]::Write($data)
            [IO.File]::AppendAllText((Join-Path $PWD $log), $data)
            $recent += $data
            if (!$sent -and $recent.Contains($prompt)) {
                $uart.Write('U')
                $sent = $true
            }
            if ($recent.Length -gt 256) {
                $recent = $recent.Substring($recent.Length - 256)
            }
        }
        Start-Sleep -Milliseconds 10
    }
} finally {
    $uart.Dispose()
}
```

## Required evidence per row

- [ ] Boot reports the expected actual HCLK and heap with no unexpected fallback.
- [ ] M7 queue, timer, scheduler, WFI, stack and diagnostics regressions pass.
- [ ] M8 enumerates led0 and uart0. Duplicate registration, resource
  conflicts (including protected SWD and the USART MMIO alias), transaction
  rollback, full tables, lifecycle errors, old handles, competing tasks
  and failed hardware-cleanup simulation pass.
- [ ] 100,000 mock register/lookup/init/open/close/deinit/unregister
  rounds complete, with no remaining claims from the churn.
- [ ] DS0 turns on and off, then maintains the approximately 500 ms
  on/off heartbeat after completion. Capture the observation duration.
- [ ] The console echoes the byte U and prints the echo marker. No
  unexpected UART errors, panic, fault, silent hang or debug-lockout.
- [ ] Capture nonzero DWT counts and maximums for register, lookup,
  claim-and-init, conflict, open, close, and masked metadata. Capture
  controller, worker, service, Idle and MSP peaks and check stack headroom.
- [ ] UART prints `[M8] PASS`. Continue capture through the heartbeat.
  Record actual passes, failures and any retest with the exact ELF hash.

The stress phase records 100,000 samples for each metadata/lifecycle
maximum. End-to-end cycle observations can include scheduler/IRQ
preemption. The conflict path uses one explicitly timed SWD pin conflict.
The masked measurement covers registry work between DWT reads inside
PRIMASK. It excludes mask entry/exit and statistics bookkeeping. Record
both cycle counts and clock-converted durations, with probe and UART
conditions. These observations are empirical maxima.

## Reliability and regression checks

Use a fresh log on each boot. Repeat the prompt and echo step when a
boot runs through M8. Record which ELF and clock/heap profile you use for
the repetitions, the exact command exit codes and any anomalies.

```powershell
1..20 | ForEach-Object {
    probe-rs read @probe b32 0xE000ED00 1
    if ($LASTEXITCODE -ne 0) { throw "Attach failed at $_" }
}
1..5 | ForEach-Object {
    probe-rs download @probe --verify --reset $elf
    if ($LASTEXITCODE -ne 0) { throw "Program/Verify failed at $_" }
}
```

- [ ] Press physical RESET five times and confirm SWD attach and normal
  boot each time. Cold-start five times with BOOT0 low and confirm
  independent starts, then run one cold-start round without ST-Link
  connected. Use a separate UART adapter for the detached test.
- [ ] Confirm DS0 heartbeat and UART after the detached image reaches
  PASS. Record the detached observation duration.
- [ ] For a separate approved terminal diagnostics regression, use the
  [M1 panic and M2 fault procedures](../TESTING.md) on the preserved
  profiles and record the outcomes. During ordinary M8 runs retain any
  unexpected terminal trace. Restore the accepted M8 image only with
  approved Flash overwrite.

Use `llvm-nm $elf | Select-String ' M8_STATUS$'` for the diagnostic
address and `probe-rs read @probe b32 <address> 1` to read it.
`0x4d385041` is PASS, `0x4d384641` is validation FAIL, and
`0x4d385541` means console-gated validation. The console-free build is
useful for cross-build and SWD checks. It cannot satisfy UART acceptance.

Save a dated board record after collecting evidence. Include a row for
each profile with commit, build command, ELF path, SHA-256, tools, Flash,
SRAM, UART log, stack and cycle results and separate checklist outcomes.
