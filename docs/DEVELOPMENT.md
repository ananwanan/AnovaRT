# Development guide

The active STM32 workflow uses Rustup, Rust stable 1.100.0 and probe-rs 0.32.0. Rustup selects the toolchain, components and target from rust-toolchain.toml. The workspace has no external Cargo dependencies.

```powershell
git clone --branch dev https://github.com/ananwanan/AnovaRT.git
cd AnovaRT
cargo m0-build
cargo fmt --all -- --check
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked --workspace --release --target thumbv7m-none-eabi -- -D warnings
python scripts/check_progress.py
```
Build output is `target/thumbv7m-none-eabi/release/anova-firmware`. Install the optional flashing tool with `cargo install probe-rs-tools --version 0.32.0 --locked`. See [M0 hardware acceptance](TESTING.md#m0-hardware-acceptance) before using the `cargo m0-run` runner. Windows ST-Link drivers are available from [STMicroelectronics](https://www.st.com/en/development-tools/stsw-link009.html).

Branch policy: dev is the intended default and integration branch; main is for stable releases; create feature branches such as feat/m0-bootstrap from dev. Each milestone PR must link acceptance records. Never force-push shared branches.

## M1 build profiles

Run `cargo m1-build` for the default HSI image with candidate USART1 pins untouched. The hardware procedure shows how to select the independent confirmation features, create separate artifacts and verify programming. [M1 hardware acceptance](TESTING.md#m1-hardware-acceptance)

| Alias | Firmware |
|---|---|
| `cargo m0-build` / `cargo m0-run` | Independent M0 firmware and runner |
| `cargo m1-build` | M1 normal startup |
| `cargo m1-hse-fallback-build` | Inject HSE startup failure |
| `cargo m1-pll-fallback-build` | Inject PLL lock failure |
| `cargo m1-switch-fallback-build` | Inject SYSCLK switch failure |
| `cargo m1-panic-build` | Trigger a startup panic |

Enable only one fault or panic test profile per build. Add `--features log-debug` or `--features log-trace` to increase compile-time log verbosity. The default minimum level is INFO. Use `--target-dir` to keep simultaneous ELF artifacts distinct. Host filter tests run with `cargo test --locked -p anova-kernel --features log-debug` and again with `log-trace`.

## Target selection and deferred boards

The only active target is thumbv7m-none-eabi on the current STM32F103ZET6 board. The M0 Cargo aliases select the firmware package, target and board-specific linker and runner. Host-only tests of portable logic remain applicable. Raspberry Pi 4B (candidate aarch64-unknown-none) and other boards are documentation-only deferred targets. Do not install their toolchains, add Cargo targets or runners, generate firmware images, run emulators, flash or debug them for current milestones. The Raspberry Pi target is a future bare-metal port, not a Linux application. See [platform policy](boards/README.md).

## Build M2

```powershell
cargo m2-build
cargo m2-build --features confirmed-hse-8mhz,confirmed-usart1 --target-dir target/m2-board/normal
python scripts/check_m2_elf.py target/m2-board/normal/thumbv7m-none-eabi/release/anova-firmware
```

The default build uses HSI and leaves USART1 pins untouched. The confirmed
build uses the validated 8 MHz crystal and USART1 mapping. M2 takes precedence
over its M1 dependency and shares its clock and console setup. Select at most
one interrupt, fault, clock-injection or panic test per target build. Board
confirmation and log verbosity flags can accompany one profile. Use
`cargo m2-run` only with operator approval to overwrite Flash. The
[hardware procedure](validation/M2-hardware-template.md) covers building
separate images, capturing evidence and restoring the normal firmware.


## M3 firmware

```powershell
cargo m3-build
cargo m3-no-heap-build
python scripts/check_m3_elf.py target/m3/thumbv7m-none-eabi/release/anova-firmware --profile tlsf
python scripts/check_m3_elf.py target/m3-no-heap/thumbv7m-none-eabi/release/anova-firmware --profile no-heap
```

The default aliases use HSI and avoid USART1 pin configuration. Enable the
existing confirmation features only after confirming the board. The M3 aliases
write to their own directories under `target`. For a different clock or
console configuration, invoke `cargo build` with an isolated target directory
as shown in the [board procedure](validation/M3-hardware-template.md).

Use `ANOVART_HEAP_BYTES` for a different TLSF arena reservation. The firmware
accepts an eight-byte multiple from 4,096 through 65,536 before linking. The
linker enforces the actual available SRAM. Pass the same size to the ELF
checker with `--heap-bytes`. Clear the environment override after the custom
build. `cargo m3-run` invokes the existing SWD runner and overwrites Flash.
Follow the approval procedure before running it.

## M4 task context

Build with `cargo m4-build` for TLSF or `cargo m4-no-heap-build` for static
stacks without a heap. The corresponding run aliases overwrite Flash.
The [M4 procedure](validation/M4-hardware-template.md) lists board approvals,
isolated clock/allocator profiles, verified downloads, UART and standalone
reset checks. See the [design](task/OVERVIEW.md) and [implementation plan](task/PLAN.md).

## M5 validation firmware

Use `cargo m5-build` for TLSF or `cargo m5-no-heap-build` for the
heap-free image. Both default profiles use HSI and leave USART1 disabled.

On the Elite ME V6 with confirmed 8 MHz HSE and USART1 wiring, use
`cargo m5-board-build` to build the HSE/PLL and TLSF profile with a
115200 8N1 console. Open the UART monitor before running
`cargo m5-board-run`. Run aliases overwrite Flash and require operator
approval. For the clock, heap and Tick-wrap acceptance matrix, see the
[board procedure](validation/M5-hardware-template.md).

## M6 validation firmware

Build HSI without UART with `cargo m6-build` or
`cargo m6-no-heap-build`. The M6 feature selects the synchronization
workload on the shared scheduler runtime. For USART1 capture, use the
HSI console aliases or the HSE board aliases in the
[M6 hardware procedure](validation/M6-hardware-template.md).

## M7 IPC and timer images

`cargo m7-build` selects TLSF and `cargo m7-no-heap-build` selects
No Heap. Use `m7-hsi-console` and `m7-board` for UART-enabled 8 MHz
and 72 MHz builds, with the optional `-no-heap` before `-build` or
`-run`. Use `cargo m7-wrap-build` for the forced-wrap HSI console image.
Every profile uses a dedicated target directory. `-run` programs Flash
with the existing SWD runner and requires operator approval. Follow the
[M7 hardware procedure](validation/M7-hardware-template.md).

## M8 device model images

`cargo m8-build` selects TLSF and `cargo m8-no-heap-build` selects
No Heap, both with USART1 disabled. The `m8-hsi-console` and
`m8-board` variants select confirmed USART1 with HSI or confirmed
HSE/PLL respectively. Append `-no-heap` before `-build` or `-run` to
select No Heap. Each variant has a separate target directory.
Run aliases program the board and require Flash approval.
See the [M8 bench procedure](validation/M8-hardware-template.md).

## M9 peripheral images

`cargo m9-build` selects TLSF and `cargo m9-no-heap-build` selects No
Heap with HSI and USART1 disabled. The `m9-hsi-console` and `m9-board`
variants enable the confirmed console with HSI or HSE/PLL respectively.
Append `-no-heap` before `-build` or `-run` for No Heap. Run aliases
program Flash and require approval.

Use `cargo m9-button-probe-build`, `cargo m9-adc-probe-build`,
`cargo m9-buzzer-diagnostic-build` or `cargo m9-acceptance-build` for
opt-in HSI No Heap workloads. For all four clock/heap combinations,
select the workload and profile with the [capture script](../scripts/validation/m9-hardware.ps1).
It uses 100 kHz SWD, identifies the image by SHA-256, and records raw
UART and pre/post SWD checks. The [hardware procedure](validation/M9-hardware-template.md)
covers the separate operator measurements.

## M10 probe build

Run `./scripts/validation/m10-hardware.ps1 -Profile hsi-no-heap -BuildOnly` from the repository root. Available profiles also include `hsi-tlsf`, `hse-no-heap` and `hse-tlsf`. The feature is `m10-probe`. Review the [hardware worksheet](validation/M10-hardware-template.md) before enabling the probe on the board.

Use `./scripts/validation/m10-hardware.ps1 -SharedBus -Profile hsi-no-heap -BuildOnly`
to build the scheduled SPI2 validation. The `m10-shared-i2c` firmware
feature adds the scheduled I2C1 endpoint and a read-only EEPROM check.
Build it locally with `cargo build --locked --release --target thumbv7m-none-eabi -p anova-firmware --features m10-shared-i2c`.
Enable this profile on the board after confirming the external pull-ups.

## M11 pin-safe diagnostics

`cargo m11-build` and `cargo m11-no-heap-build` use HSI and leave USART1
disabled. The four console builds use the same diagnostic with independent
ELF paths. Each row has a `-run` alias that replaces `-build` and programs
Flash after operator approval.

| Clock | Heap | Build alias | Profile directory under `target/m11` |
| --- | --- | --- | --- |
| HSI 8 MHz | No Heap | `cargo m11-hsi-console-no-heap-build` | `hsi-no-heap` |
| HSI 8 MHz | TLSF | `cargo m11-hsi-console-build` | `hsi-tlsf` |
| HSE/PLL 72 MHz | No Heap | `cargo m11-board-no-heap-build` | `hse-no-heap` |
| HSE/PLL 72 MHz | TLSF | `cargo m11-board-build` | `hse-tlsf` |

`m11` enables the software diagnostic and `m11-acceptance` adds confirmed
USART1. No feature applies LCD or touch pin configuration. The
`m11-acceptance-build` alias selects HSI with No Heap. See the
[M11 test procedure](validation/M11-hardware-template.md) for UART
capture, image verification and SWD commands.
