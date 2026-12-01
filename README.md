# AnovaRT

**English | [简体中文](README.zh-CN.md)**

A Rust-first, open-source embedded real-time operating system (RTOS), independent of AnovaOS.

## Goals
- Self-developed, modular preemptive real-time kernel and register-level drivers.
- Portable architecture, chip and board support layers.
- Primary and only active target: STM32F103ZET6 (Cortex-M3, 512 KiB Flash, 64 KiB SRAM).
- Future optional targets: Raspberry Pi 4 Model B (AArch64) and other boards. These are planned, not implemented or validated.
- Optional storage, shell, graphics and application SDKs.

## Platform policy
Develop, build, flash, debug and validate only the current STM32 board. Keep portable interfaces extensible, but do not implement, build, emulate or test secondary boards unless the maintainer explicitly activates a port. Secondary targets do not gate milestones, CI or releases.

## Status
The M0 bare-metal firmware builds for the Elite ME V6 and has passed maintainer-reported [hardware acceptance](docs/validation/M0-2026-11-28.md). See the [development guide](docs/DEVELOPMENT.md) for build and flash commands.

M1 clock, USART1, logging and panic diagnostics passed local verification and maintainer-reported [hardware acceptance](docs/validation/M1-2026-11-28.md). `cargo m1-build` defaults to HSI and leaves USART1 pins untouched until the operator confirms the board parameters.

M2 adds Cortex-M3 interrupt control, a 1 ms SysTick timebase and terminal fault diagnostics. Build with `cargo m2-build`. The maintainer confirmed [hardware acceptance](docs/validation/M2-2026-11-28.md).

M3 adds fixed-size memory pools, an optional TLSF heap and MSP stack diagnostics. `cargo m3-build` includes TLSF. `cargo m3-no-heap-build` builds the heap-free profile. Local verification and maintainer-reported [board acceptance](docs/validation/M3-startup-retest-2026-11-28.md#hardware-acceptance) passed. See the [memory overview](docs/memory/OVERVIEW.md).

M4 adds cooperative task contexts with independent static stacks, SVC startup, and PendSV switching. Build with `cargo m4-build` (TLSF) or `cargo m4-no-heap-build`. Local checks and board acceptance passed. See the [M4 hardware record](docs/validation/M4-hardware-2026-11-28.md).

M5 adds fixed-priority preemption, five-tick round robin, blocking and interrupt-driven Idle. Build the validation image with `cargo m5-build` (TLSF) or `cargo m5-no-heap-build`. See the [scheduler overview](docs/scheduler/OVERVIEW.md) and the [hardware procedure](docs/validation/M5-hardware-template.md). Board acceptance is tracked in [Progress](docs/PROGRESS.md).

M6 adds allocation-free mutexes with transitive priority inheritance, semaphores and event flags. Build the validation image with `cargo m6-build` (TLSF) or `cargo m6-no-heap-build`. See the [synchronization design](docs/sync/OVERVIEW.md) and [board procedure](docs/validation/M6-hardware-template.md).

M7 adds bounded message queues, interrupt-safe send and one-shot and periodic software timers. Build with `cargo m7-build` (TLSF) or `cargo m7-no-heap-build`. See the [IPC overview](docs/ipc/OVERVIEW.md), [timer overview](docs/timer/OVERVIEW.md) and [board acceptance record](docs/validation/M7-hardware-2026-11-29.md).

M8 adds a fixed-capacity device registry, transactional resource claims, exclusive handles and LED/USART1 adapters. Use `cargo m8-build` (TLSF) or `cargo m8-no-heap-build` for builds without USART1. The four console-enabled profiles passed local checks and board acceptance. See the [device overview](docs/device/OVERVIEW.md) and [board acceptance record](docs/validation/M8-hardware-2026-11-30.md).

M9 adds GPIO/EXTI buttons, ADC1, timer/PWM and buzzer diagnostics. The maintainer closed M9 with the buzzer acoustic failure, independent ADC measurements and remaining reliability checks recorded for follow-up. See the [M9 hardware record](docs/validation/M9-hardware-2026-12-01.md).

M10 is in progress. The V6 firmware has registry-backed shared SPI2 and I2C1 with priority inheritance and interrupt-driven DMA waits. I2C1 board validation awaits external pull-ups. See the [M10 bus overview](docs/buses/OVERVIEW.md).

M11 is in progress. The display and touch foundations support RGB565 partial drawing, a static pixel cat, touch filtering and calibration, and bounded events through the device registry. The pin-safe diagnostic runs under the STM32 scheduler. Physical panel drivers await identification of the installed LCD and touch module. See the [display overview](docs/display/OVERVIEW.md) and [touch overview](docs/touch/OVERVIEW.md).

## Documentation
- [Roadmap](docs/ROADMAP.md)
- [Progress](docs/PROGRESS.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Development](docs/DEVELOPMENT.md)
- [Testing and acceptance](docs/TESTING.md)
- [Platform support policy and matrix](docs/boards/README.md)
- [STM32F103ZE board](docs/boards/stm32f103ze.md)
- [Raspberry Pi 4B (deferred)](docs/boards/raspberry-pi-4b.md)
- [Agent instructions](AGENTS.md)
- [Contributing](CONTRIBUTING.md)
- [Security](SECURITY.md)

Run `python scripts/check_progress.py` to validate milestone records.

## Branches
Development takes place on dev; main is reserved for stable releases. Feature branches start from dev.

## License
[Apache License 2.0](LICENSE). Personal and commercial use are royalty-free under its terms. Retain applicable copyright, license and NOTICE information. Third-party materials retain their respective licenses.
