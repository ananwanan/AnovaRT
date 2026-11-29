# M9 EXTI and synthetic button bench check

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

## 2026-11-30 board evidence

Windows PowerShell, ST-Link V2.1 via SWD at 100 kHz, COM5 at 115200 8N1, HSI and No Heap.

- An initial image programmed with Verify and reached M7's million-message stress workload. The capture ended before the EXTI check.
- Commit d0ed9f2 moved the self-check earlier. ELF SHA-256 E3B623ABCF8BCD5DB00A7EF3C4F8E864B9E1BCFC3625A9B936B5B5C0E3FAD022 programmed with Verify and emitted Unexpected IRQ IPSR=22. The M2 assembly dispatcher supplies an external IRQ index, while the first implementation compared exception numbers.
- Commit 12cf7aa corrects the dispatch index. The corrected ELF SHA-256 is E3B8635F01079B489E6BCD08FB11CBE93768FD77A23AFBD6CFC4EB4129D0E0AC. The release build succeeded. The probe remains visible, but repeated attach attempts, including connect under reset, reported SwdApWdataError. Corrected image programming and UART acceptance remain pending a physical reconnect.
- Raw UART captures are under target/m9-exti-board and target/m9-exti-button-board.
