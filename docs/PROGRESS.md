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
| M9 | Basic peripherals | in_progress |
| M10 | Buses and DMA | planned |
| M11 | LCD and touch | planned |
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


M9 remains in progress. The [output bench record](validation/M9-outputs-2026-11-30.md)
adds verified PB5 PWM pin readback, TIM4 update IRQ and timed PB8 drive in
four HSI/HSE and No Heap/TLSF profiles, using configuration evidence found
in the existing local ME reference archive. The [physical button run](peripherals/EXTI.md)
covers HSI No Heap. Audible confirmation, ADC voltage comparison and
the remaining reliability checks are still open.


The [V6-specific diagnosis on 2026-12-01](validation/M9-diagnostics-2026-12-01.md)
confirms the PB8 active-high circuit from the supplied schematic. Direct
pin readback verifies its high, low and 2 kHz states, while the maintainer
reports no sound both before and after removing the paper seal. Buzzer
acoustic acceptance remains open despite verified PB8 control. ADC calibration and an operator sweep now reach 0 and 4093-4094
counts, with stable middle readings. Absolute voltage comparison remains open.
