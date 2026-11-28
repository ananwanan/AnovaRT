# M7 Elite ME V6 hardware acceptance

Record the date and time zone, commit, tool versions, probe and board
identifiers, run configuration, ELF SHA-256, command exit codes and UART
transcript for each run. Use BOOT0 low, the confirmed HSE crystal and
USART1 routing, 115200 baud, 8N1 and no flow control.

**Each download overwrites Flash. Obtain explicit maintainer approval
and agree on the backup before proceeding.** The [M6 bench procedure](M6-hardware-template.md)
provides the approved Flash backup command for the same board and probe.

| Profile | Build alias | ELF folder | Heap bytes |
|---|---|---|---:|
| HSI 8 MHz, No Heap | `cargo m7-hsi-console-no-heap-build` | `m7-hsi-console-no-heap` | 0 |
| HSI 8 MHz, TLSF | `cargo m7-hsi-console-build` | `m7-hsi-console` | 12288 |
| HSE/PLL 72 MHz, No Heap | `cargo m7-board-no-heap-build` | `m7-board-no-heap` | 0 |
| HSE/PLL 72 MHz, TLSF | `cargo m7-board-build` | `m7-board` | 12288 |
| HSI forced Tick wrap, No Heap | `cargo m7-wrap-build` | `m7-wrap` | 0 |

Open the USART1 capture before each Flash or boot cycle. Use the
[M6 PowerShell capture](M6-hardware-template.md#clock-and-allocator-matrix)
with the actual COM port and a distinct log filename per M7 run. Build
the selected row, fill in its folder and heap size, and run:

```powershell
$profile = 'm7-hsi-console-no-heap'
$heapBytes = 0
$elf = "target/$profile/thumbv7m-none-eabi/release/anova-firmware"
$probe = @('--chip','STM32F103ZETx','--protocol','swd','--speed','100')
python scripts/check_m7_elf.py $elf --heap-bytes $heapBytes
if ($LASTEXITCODE -ne 0) { throw 'M7 ELF check failed' }
Get-FileHash $elf -Algorithm SHA256
probe-rs download @probe --verify --reset $elf
if ($LASTEXITCODE -ne 0) { throw 'M7 Flash/Verify failed' }
```

The corresponding console aliases also offer `cargo m7-hsi-console-no-heap-run`
and the other `-run` variants through the workspace SWD runner. These
aliases program Flash. Both console-free profiles publish the linked
`M7_STATUS` word. The PASS value is `0x4d375041`. A small value is the
most recent stage. `0x4d374457` indicates a DWT acceptance failure.
Locate the address with `llvm-nm $elf | Select-String ' M7_STATUS$'`
and read it with `probe-rs read @probe b32 <address> 1`.

| Stage | Expected evidence |
|---|---|
| 1 | Reported HCLK/heap, service context, one-shot runs once. With the wrap alias, the logged start is near `0xffffffff` and the callback Tick is after wrap. |
| 2 | Capacity-one and empty/full behavior. A high-priority producer blocks. A newly freed cell is committed to it ahead of a barging send. Values arrive FIFO. |
| 3 | Empty queue finite wait expires. A blocked receiver is cancelled once. A reaped task generation cannot cancel its replacement. |
| 4 | Software-pended DMA1 channel 2 IRQ hands a message to the blocked receiver, queues a second message and observes full on a third attempt. Blocking IRQ calls and Thread Mode ISR calls are rejected. No DMA peripheral is configured. |
| 5 | Sixteen simultaneous expirations, then stop, restart, period change, slot reuse, and callback self-stop. Callback attempts to block fail. |
| 6 | Two producers and two consumers transfer exactly 1,000,000 verified 32-byte messages. Sequence windows detect gaps and duplicates. Concurrent one-shot/periodic timers, mutex, semaphores and event flags operate throughout. Progress appears every 100,000 messages or 10,000 delivered ticks. |
| 7 | Service and Idle block/wake, WFI entry, stack canaries and watermarks, DWT summaries, final PASS and 500 ms DS0 heartbeat. Keep UART capture running to assess post-PASS stability. |

For each row require the expected clock, heap and wrap setting, every
applicable stage, `[M7] QUEUE STRESS PASS count=1000000`, populated
required DWT categories, `[M7] PASS` and no panic or fault. Capture
UART failure and stage information before retrying. Note that the IRQ
uses software NVIC pending and no peripheral driver.

## Acceptance checklist

- [ ] Five profiles pass, including all clock/heap combinations and forced wrap.
- [ ] FIFO, full/empty, blocking send/receive, one-million verified MPMC messages.
- [ ] IPC timeout, cancellation, direct handoff and external IRQ send.
- [ ] One-shot, periodic, stop, restart, slot reuse and simultaneous timers.
- [ ] Callback Thread Mode check, blocking rejection, Idle WFI and wake.
- [ ] 8 MHz and 72 MHz DWT data, Flash/SRAM totals and MSP/PSP watermarks.
- [ ] Twenty consecutive successful SWD connections.
- [ ] Five consecutive downloads and Verify successes.
- [ ] Five physical RESET presses and five cold boots, all successful.
- [ ] Detached ST-Link run using separately connected USART1.
- [ ] USART1 output and PASS recorded, no Panic or Fault.
- [ ] Record the duration and behavior of detached operation after PASS.

For SWD repetition, use the approved probe configuration above:

```powershell
1..20 | ForEach-Object {
    probe-rs read @probe b32 0xE000ED00 1
    if ($LASTEXITCODE -ne 0) { throw "SWD attach failed at run $_" }
}
1..5 | ForEach-Object {
    probe-rs download @probe --verify --reset $elf
    if ($LASTEXITCODE -ne 0) { throw "Download/Verify failed at run $_" }
}
```

Record each RESET and cold boot independently. Use a separate capture
for the detached run. Review the actual HCLK and compare matching 8 MHz
and 72 MHz profiles. Keep the ST-Link detached through the final PASS
and post-PASS observation.

## Cycle counter measurements

The first 32 samples per populated category produce cycle min, max,
integer mean, nearest-rank P50/P95/P99 and sample count. CounterRead
estimates timestamp overhead. IPC send, receive, full, empty, direct
handoff, block registration, cancellation and ISR send wrap the relevant
scheduler state operations under PRIMASK. QueueTimeout measures elapsed
time from the thread call through completion collection and includes
the wait and dispatch. Timer start, stop and restart measure serialized
manager operations. Single and simultaneous expiration measure the
timer scan before recording expiry timestamps and requesting a wake.
TimerWake measures service notification to resumed service execution.
CallbackLatency measures the first latched expiry timestamp through
pre-call dispatch. SysTick includes the shared M5/M6/M7 scheduler path.
Transaction measures the runtime closure, scheduler decision and any
PendSV request with PRIMASK entry/restore outside the interval. PendSV
software comes from the shared assembly bridge and excludes hardware
exception entry and unstacking. UART output runs after sampling is frozen.

Record the first-32 sample summaries, the running transaction maximum,
32-byte message size, depth-one and depth-16 queues, 16-slot timer scan,
and the maximum event wait in delivered ticks during stress. Compare
matching M6 snapshot rows only where boundaries and load are comparable.
The observed maxima are sample results, and no hard-real-time WCET
claim follows from them.
