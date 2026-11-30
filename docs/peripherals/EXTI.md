# M9 EXTI and synthetic button bench check

For the remaining clock/heap runs and the physical press, hold, alternating
and simultaneous input sequence, use the [M9 hardware procedure](../validation/M9-hardware-template.md#physical-buttons-and-reliability).

Build the HSI No Heap image with the confirmed VCP routing. The runner programs and verifies Flash, so obtain operator approval before running it.

```powershell
cargo build --locked --release --target thumbv7m-none-eabi -p anova-firmware --features m9,confirmed-usart1 --target-dir target/m9-exti-button-board
cargo run --locked --release --target thumbv7m-none-eabi -p anova-firmware --features m9,confirmed-usart1 --target-dir target/m9-exti-button-board
```

Monitor the confirmed serial port at 115200 8N1. Early in the M7 workload, the M9 self-check acquires seven EXTI lines and five NVIC vectors in the device registry. Software-triggered interrupts exercise the Cortex-M exception dispatcher and a capacity-one M7 ISR-safe queue. Two passes check shared-vector pending bits, expected queue overflow, masking, route teardown and reinitialization. Three routes are fed into the portable button debouncer with synthetic input levels, and a 20-tick task sleep gives each transition time to settle.

The expected result is:

```text
[M9][EXTI] PASS SOFTWARE_ONLY EXPECTED_DROPS=2 DEBOUNCE=PASS_SYNTHETIC_LEVELS
```

The existing M7 million-message stress workload starts after this line. For a full acceptance run, capture the later M7 and M8 results separately. The button routes must still be verified using measured idle and pressed voltages, confirmed pull configurations, and real GPIO edges.

## Physical button EXTI probe

On the Elite ME V6, build the opt-in probe with the confirmed USART1 routing:

```powershell
cargo build --locked --release --target thumbv7m-none-eabi -p anova-firmware --features m9-button-probe --target-dir target/m9-button-exti
```

After programming and verification, open COM5 at 115200 8N1 and reset with
all buttons released. Wait for `[M9][BUTTON][EXTI] READY` immediately after the
EXTI self-check. This profile enters the probe before the M7 stress workload
and M8 validation. The probe uses pull-down for PA0 (WKUP) and pull-up for
PE4 (KEY0) and PE3 (KEY1). Both physical edges are routed to EXTI. The
dispatcher acknowledges pending bits and latches activity for the task,
which calls the portable debouncer with a 20-tick window. Press and hold
each button separately, then release it. Each key must report one
`Pressed` and one `Released` on its expected line, with no repeated events
while held and no events from the other keys.

## 2026-11-30 board evidence

- The physical EXTI probe (SHA-256 `45F2D33B247D2413D374750BF5DB11A2C8630F574CA6287483E6A1AA0092D6DD`) passed Flash verification at 100 kHz in 31.24 s. COM5 reported software EXTI PASS and physical idle levels `WKUP=0 KEY0=1 KEY1=1`. In the operator's sequential hold-and-release run, WKUP on EXTI0 reported ticks 72380/75669, KEY0 on EXTI4 reported 76598/81077, and KEY1 on EXTI3 reported 82146/85985. Each produced exactly one Pressed and one Released event in order, with no repeated or cross-key events in the capture. This run covers the HSI No Heap physical probe. Capture: `target/m9-button-exti/uart-2026-11-30.log`.

- The weak bias probe (SHA-256 `D449C39950DA0EB815EA67FBEC281D7016B6438B1C3659BEB6355978708B82B1`) passed Flash verification at 100 kHz in 30.93 s. With all keys released, COM5 reported `UP=111 DOWN=000`. The operator then held WKUP, KEY0 and KEY1 separately. The held pairs were `111/100`, `101/000` and `110/000`, respectively, and each release returned to `111/000`. Only the expected input changed in each pair. For this board, the observations support pull-down and active high on WKUP (PA0), and pull-up and active low on KEY0 (PE4) and KEY1 (PE3). The probe used GPIO polling, so physical EXTI dispatch and debounced events remain open. Capture: `target/m9-button-bias/uart-2026-11-30.log`.

- The early raw button probe (SHA-256 `699A5AD081394908EEDF0A56C65A4426DA2781FEAA68255269B476747321E1A9`) passed Flash verification at 100 kHz in 38.76 s. After reset, COM5 showed the software EXTI pass and raw initial levels `WKUP=1 KEY0=1 KEY1=1`. During the operator's sequential button check, the floating-input capture included all eight combinations and did not establish clean independent transitions. No changes were logged in a three-second observation after the operator reported completion. Input bias, active polarity and physical EXTI acceptance remain open. Capture: `target/m9-button-probe/uart-early-probe-2026-11-30.log`.

Windows PowerShell, ST-Link V2.1 via SWD at 100 kHz, COM5 at 115200 8N1, HSI and No Heap.

- An initial image programmed with Verify and reached M7's million-message stress workload. The capture ended before the EXTI check.
- Commit d0ed9f2 moved the self-check earlier. ELF SHA-256 E3B623ABCF8BCD5DB00A7EF3C4F8E864B9E1BCFC3625A9B936B5B5C0E3FAD022 programmed with Verify and emitted Unexpected IRQ IPSR=22. The M2 assembly dispatcher supplies an external IRQ index, while the first implementation compared exception numbers.
- Commit 12cf7aa corrects the dispatch index. The corrected ELF SHA-256 is E3B8635F01079B489E6BCD08FB11CBE93768FD77A23AFBD6CFC4EB4129D0E0AC. The release build succeeded. The probe remains visible, but repeated attach attempts, including connect under reset, reported SwdApWdataError. Corrected image programming and UART acceptance remain pending a physical reconnect.
- After the maintainer checked the SWD jumper and powered up with BOOT0 high and BOOT1 low, STM32CubeProgrammer 2.24.0 and probe-rs both read CPUID `0x411FC231` at 100 kHz. The reset and boot changes were made together, so the cause of recovery remains unconfirmed.
- The corrected ELF built from checkout `1d3a477` matched the SHA-256 above. `probe-rs download --chip STM32F103ZETx --protocol swd --speed 100 --binary-format elf --verify` with that ELF exited 0 in 40.59 s. After the Flash boot jumper was restored, `probe-rs reset --chip STM32F103ZETx --protocol swd --speed 100` exited 0, and a post-boot CPUID read returned `0x411FC231`. COM5 reached the M9 check and emitted `[M9][EXTI] FAIL Io` before continuing to M7 queue stress. The failing assertion and physical button acceptance remain open.
- Raw UART captures are under target/m9-exti-board and target/m9-exti-button-board. The corrected Flash boot capture is `target/m9-exti-button-board/uart-corrected-flash-2026-11-30.log`.
- The diagnostic ELF (SHA-256 `501A93E48BA35D4FAC6AF39F42F7BBBD3E89557AF49DE60AD523E01238DF8690`) passed Flash verification at 100 kHz in 41.29 s. After reset, COM5 reported `[M9][EXTI] FAIL stage=masked line5_pending=false`. RM0008 section 10.3.5 specifies that SWIER sets the pending bit only when the line is enabled in IMR. The validation now expects the masked line's pending bit to stay clear while the shared vector delivers line 6. The diagnostic capture is `target/m9-exti-diagnostics/uart-2026-11-30.log`. The revised assertion still needs board verification.
- The revised diagnostic ELF (SHA-256 `30B4C0B221D249E12BC2B74F199B8E480E0BF09A395789BCD818E8494C8ED3D3`) passed Flash verification at 100 kHz in 41.32 s. Flash boot on the HSI No Heap profile emitted `[M9][EXTI] PASS SOFTWARE_ONLY EXPECTED_DROPS=2 DEBOUNCE=PASS_SYNTHETIC_LEVELS` on COM5. The capture is `target/m9-exti-diagnostics/uart-mask-fix-2026-11-30.log`. Physical button acceptance remains open.
