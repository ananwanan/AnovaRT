# M9 ADC bench procedure

The V6 rear silkscreen labels jumper 13 as the link between potentiometer ADJ and PC1. PC1 maps to ADC1_IN11. With power off, verify jumper placement. Before enabling the bench feature, measure the wiper swing relative to board ground and verify it stays within the actual VREF- to VREF+ interval. Measure the reference span separately. Use the board potentiometer and a high-impedance meter.

The feature registers pot0 with exclusive PC1, ADC1 and shared-ADC-prescaler claims. ADC1 selects PCLK2 /2 at 8 MHz or /6 at 72 MHz, uses a 239.5-cycle sample time, and bounds each reset calibration, calibration and conversion poll. Timeout powers ADC1 down; deinit releases the pin and restores the previous prescaler. Reinitialize after conversion timeout.

After operator confirmation for overwriting Flash, run from PowerShell in the repository root. Select HSI or the verified HSE crystal, and add heap-tlsf for TLSF.

```powershell
$features = 'm9,confirmed-usart1,confirmed-m9-potentiometer'
cargo build --locked --release --target thumbv7m-none-eabi -p anova-firmware --features $features --target-dir target/m9-hsi-no-heap
cargo run --locked --release --target thumbv7m-none-eabi -p anova-firmware --features $features --target-dir target/m9-hsi-no-heap
```

Monitor the verified ST-Link virtual COM port at 115200 8N1. After M8 validation, the image takes 128 ADC samples with a 10-tick sleep between samples. A successful sequence prints [M9][ADC] PASS with RAW_MIN and RAW_MAX and BENCH_COMPARISON=PENDING. This is a firmware self-check. Capture the ELF hash, measured reference, raw data and meter voltages for hardware acceptance. Repeat at fixed low, middle and high positions; estimate the wiper voltage from raw times the measured reference span divided by 4095. Use the measured VREF- offset where applicable. If the readings stay constant while the knob moves, check jumper 13, ADJ-to-PC1 continuity and wiper voltage before rerunning.

The default m9 image omits potentiometer setup and reports SKIPPED_UNCONFIRMED when the confirmed console is enabled.

## V6 ratiometric sweep probe

The V6-specific schematic confirms that R7, VDDA and VREF+ share 3V3.
The `m9-adc-probe` feature starts an early, continuously sampled PC1 probe
after the software EXTI check. It claims the existing pot0 device through
the registry and bypasses the preceding M7/M8 stress workloads. Build with
`cargo build --locked --release --target thumbv7m-none-eabi -p anova-firmware --features m9-adc-probe --target-dir target/m9-adc-probe`.
With the board's ADJ-to-PC1 jumper in place, turn R7 to each end and hold
for three seconds, then hold a middle setting. COM5 reports averages of
16 conversions, running minimum/maximum and a nominal 3,300 mV estimate.
Compare the endpoints with 0 and 4095. Absolute voltage accuracy still
requires a measured reference and input voltage.

Use the [five-point hardware procedure](../validation/M9-hardware-template.md#adc-reference-and-input)
for the independent comparison. HSI and HSE/PLL give 4 MHz and 12 MHz ADC
clocks respectively, within the 14 MHz maximum. The 100 kΩ potentiometer
has up to about 25 kΩ ideal source resistance at mid-travel. ST's ADC
accuracy table specifies a source resistance below 10 kΩ under its listed
conditions. Record board-level accuracy with the 239.5-cycle sample
setting and the actual R7 circuit. [ST STM32F103ZE datasheet](https://www.st.com/resource/en/datasheet/stm32f103ze.pdf)
