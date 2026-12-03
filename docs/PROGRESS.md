# Development progress

Initialized on 2026-11-27 (UTC+8). [progress.json](progress.json) is the machine-readable source of truth.

The maintainer confirmed that the repository M0 firmware passed hardware acceptance on the Elite ME V6. UART output remains unconfirmed.

States: planned, in_progress, blocked, implemented (awaiting acceptance), done. A done milestone requires all dependencies to be done and passing evidence with commit, environment, result and artifact. A blocked milestone requires a blocker field.

| ID | Milestone | Status |
|---|---|---|
| M0 | Bare-metal bootstrap | done |
| M1 | Clock and logging | done |
| M2 | Interrupts and exceptions | done |
| M3 | Memory management | done |
| M4 | Task context | done |
| M5 | Real-time scheduling | done |
| M6 | Synchronization | done |
| M7 | IPC and timers | done |
| M8 | Device model | done |
| M9 | Basic peripherals | done |
| M10 | Buses and DMA | in_progress |
| M11 | LCD and touch | in_progress |
| M12 | Storage devices | planned |
| M13 | Communications | planned |
| M14 | File systems | planned |
| M15 | Shell | planned |
| M16 | Resource monitoring | planned |
| M17 | Graphics rendering | planned |
| M18 | GUI and applications | planned |
| M19 | Rust SDK | planned |
| M20 | C/C++ SDK | planned |
| M21 | Loadable applications | planned |
| M22 | Platform portability | planned |

M10 has four locally verified firmware builds. The first board image read
the SPI NOR JEDEC ID using polling and DMA and passed DMA word copies.
I2C reported SCL held low. The corrected DMA IRQ workload passed all four
clock and heap profiles, including post-run SWD checks.
The registry-backed SPI2 workload also passed across all four profiles,
including priority inheritance, deadline wrap, cancellation and reuse.
The shared I2C1 path builds in all four profiles and awaits the board
pull-up check.
See the [M10 local checks](validation/M10-local-2026-12-01.md) and
[partial hardware evidence](validation/M10-hardware-2026-12-01.md).
See [shared bus validation](validation/M10-shared-bus-2026-12-02.md)
for the scheduler and registry integration checks.

M3.1鈥揗3.6 passed [local validation](validation/M3-local-2026-11-28.md). The first confirmed-HSE image passed SWD Verify and reached M2 startup output. The maintainer subsequently reported normal running after the startup fix. The maintainer also provided HSI DWT measurements and successful M3 boot checks. The maintainer confirmed all remaining hardware checks passed. See the [M3 hardware acceptance record](validation/M3-startup-retest-2026-11-28.md#hardware-acceptance). See the [M3 hardware procedure](validation/M3-hardware-template.md).

Platform scope: all 23 tracked milestones concern the active STM32F103ZET6 track; M22 is a portability design review, not a port. Raspberry Pi 4B and other boards are deferred outside the active milestone count; no implementation, builds, emulator or hardware tests are planned for them in the current phase. See [platform matrix](boards/README.md).

M0 evidence is recorded in the [local build and ELF validation](validation/M0-local-2026-11-28.md) and the [maintainer-reported hardware acceptance](validation/M0-2026-11-28.md).

M1 passed local verification and maintainer-reported hardware acceptance. [Local validation](validation/M1-local-2026-11-28.md) 路 [Hardware acceptance](validation/M1-2026-11-28.md)

M2 passed [local validation](validation/M2-local-2026-11-28.md) and [maintainer-reported hardware acceptance](validation/M2-2026-11-28.md).

M4 substage evidence is in the [local validation record](validation/M4-local-2026-11-28.md).

The [M4 board record](validation/M4-hardware-2026-11-28.md) includes stress, DWT, SWD reset and maintainer-confirmed standalone checks.

M5 passed [local verification](validation/M5-local-2026-11-28.md) and [maintainer-reported board acceptance](validation/M5-hardware-2026-11-28.md), including all four clock/heap combinations, forced Tick wrap, physical RESET and standalone cold boot.

M6 passed [local verification](validation/M6-local-2026-11-29.md) and
the maintainer supplied a passing HSI No Heap UART run and confirmed
the remaining board acceptance checks. See the
[hardware record](validation/M6-hardware-2026-11-29.md), the
[synchronization plan](sync/PLAN.md) and
[M6 hardware procedure](validation/M6-hardware-template.md).

M7 IPC and software timers passed [local verification](validation/M7-local-2026-11-29.md).
The [four HSI and HSE/PLL board runs with and without TLSF](validation/M7-hardware-2026-11-29.md)
each passed with one million verified messages, DWT measurements and stack watermarks.
The forced Tick wrap run also passed. The maintainer confirmed the remaining
reliability and detached-operation checks in the [hardware checklist](validation/M7-hardware-template.md). See the [IPC plan](ipc/PLAN.md)
and [timer plan](timer/PLAN.md) for the staged implementation.

M8 passed [local verification](validation/M8-local-2026-11-30.md) and
[board acceptance](validation/M8-hardware-2026-11-30.md). The record
includes UART and runtime measurements for both HSE/PLL profiles and
maintainer confirmation of the HSI profiles, HSE/PLL No Heap image
identity and the remaining bench checklist.


The maintainer closed M9 on 2026-12-01 with the remaining checks deferred.
In the acoustic test, the maintainer reported
silence after seal removal and under direct PB8 GPIO drive. Board-level
fault isolation and an audible retest remain open. The ADC calibrated and
converted in all four profiles, and the HSI No Heap sweep reached 0 and
4094. Independent reference and input measurements are pending.
Historical TIM/PWM and physical button results and remaining reliability
requirements are in the [hardware matrix](validation/M9-hardware-2026-12-01.md).
The integrated acceptance image builds in all four clock/heap profiles
and passed the HSI No Heap UART workload. The other three profiles
await board execution. The maintainer confirmed physical buttons, cold
boot and detached operation passed. Per-profile details and logs for
those checks were not supplied. See the [local verification record](validation/M9-local-2026-12-01.md).

M11 adds portable display and touch capabilities. The pin-safe diagnostic
passed its software workload in all four STM32 clock and heap profiles.
See the [verification record](validation/M11-local-2026-12-02.md).
The maintainer observed the physical LCD demo in the HSI No Heap profile.
UART reported a stable ILI9341 ID and successful LCD drawing.
See the [LCD bench record](validation/M11-lcd-2026-12-04.md).
The staged LCD workload adds visual prompts, polling timing and a
preemption check during physical pixel writes. The raw touch probe now
reports PEN levels, invalid samples and contact sampling time. SWD
attached successfully 20 times. After COM5 was released, all four
staged LCD profiles passed Flash verification, reported every LCD phase
and observed high-priority task preemption during actual pixel writes. The
maintainer observed the color sequence and cat. HSE TLSF passed the M7
million-message workload and M8 regression, and five consecutive 400 kHz
Flash writes verified. The operator supplied a raw touch PASS with 33
contact samples and release. Full visual acceptance, physical touch
calibration and event delivery, applicable DMA and reliability checks, and M10 closure are
pending. See the
[hardware identification](display/HARDWARE.md) and
[acceptance worksheet](validation/M11-hardware-template.md).
