# M9 V6 schematic and peripheral diagnosis, 2026-12-01

Repository base `2d6e453672544339f6a0c59fa4c279e49aa2e61c`, with working
changes on `feat/m9-hardware-acceptance`. Windows x86-64, PowerShell,
Rust 1.100.0, thumbv7m-none-eabi, probe-rs 0.32.0,
ST-Link V2-1 serial `00660052530000104E504732`, COM5 115200 8N1.
The HSI No Heap profiles below use the repository scheduler and drivers.

## V6 source inspection

The maintainer supplied the original local documentation directory.
The V6 schematic was rendered and inspected on both pages. Its SHA-256
and electrical connections are in [the board notes](../boards/stm32f103ze.md#local-reference-package-and-output-routes).
It confirms active-high PB8/Q3 buzzer control and the shared nominal 3V3
reference for the potentiometer and ADC. The EEPROM also uses PB6 as SCL,
so PWM acceptance continues to use the verified DS0/PB5 route.

## Buzzer diagnosis

The maintainer reported no short sound during the prior automatic runs.
The opt-in `m9-buzzer-diagnostic` image makes the acoustic test repeatable
with a debounced WKUP press. It drives PB8 high for 2,000 ticks, low for
2,000 ticks, and then applies a 2 kHz waveform for 2,000 ticks through the
same Q3 control pin. The latter is a diagnostic cross-check. Normal active
buzzer operation uses GPIO DC control.

ELF SHA-256 `1659A7A520A75F639327D2B11C4B0510B7A60EF144872BF06DED171A11F36C14`.
Flash programming and readback verification exited 0 in 34.01 seconds.
Three triggered sequences were captured on COM5.

- Every DC-on readback was `PB8_HIGH=true`.
- Every DC-off readback was `PB8_HIGH=false`.
- Every waveform readback reported `PIN_WAVEFORM=true`, with period 3,999 HCLK cycles and low width 2,002 cycles at nominal 8 MHz.
- Every PWM-off readback was `PB8_HIGH=false`.
- The maintainer reported both the DC interval and the waveform interval silent. Acoustic acceptance failed.

The evidence establishes digital control at PB8. It does not establish
Q3 collector voltage, coil supply/current, buzzer integrity or analog
amplitude. Those remain physical fault-isolation measurements. Raw logs
are `target/m9-buzzer-diagnostic/flash.log` and
`target/m9-buzzer-diagnostic/uart-2026-12-01.log`.

### Unsealed buzzer follow-up

The same HSI diagnostic ELF was programmed and verified again in 34.03
seconds after seal removal. The maintainer still reported silence while
DS0 lit on WKUP trigger. Pin readbacks again showed both DC levels and
the 2 kHz waveform. Capture is
`target/m9-buzzer-diagnostic/uart-unsealed-2026-12-01.log`.

A separate CubeProgrammer Hot Plug test halted the core, selected the
reference example's 50 MHz push-pull GPIO mode for PB8, and directly wrote
GPIOB_ODR to hold PB8 high for three seconds. IDR/ODR readback was
`0000FF33/00000130` while high and `0000FE33/00000030` after restoring low.
The original GPIO configuration was restored, the core resumed, and the
firmware was reset. The successful direct-write command exited 0. An
earlier write attempt to BSRR failed and is excluded from the result.
The maintainer reported no sound during the direct test. The supplied
`实验2 蜂鸣器实验` demo configures PB8 as 50 MHz push-pull, initializes it
low, and alternates 300 ms low and 300 ms high. The direct test matched
the pin, electrical mode and active level, holding high for three seconds.
The result leaves the 3V3 supply at the buzzer, R106, Q3 switching and the
buzzer itself to be checked on the board. Raw capture is
`target/m9-buzzer-diagnostic/cube-direct-rw-2026-12-01.log`.

## ADC sweep probe

The opt-in `m9-adc-probe` uses the existing pot0 registry adapter and
its exclusive ADC1, PC1 and prescaler claims. ADC initialization and
calibration succeeded. A sample is the average of 16 bounded conversions,
reported every 250 ticks with cumulative minimum and maximum. The
millivolt field is explicitly a nominal 3,300 mV calculation.

ELF SHA-256 `043957D1C95F80CA99B610330798BE48DB60482FC4FBF4FD68D864283CC922F5`.
Flash programming and readback verification exited 0 in 32.77 seconds.
Initial stationary readings were 2,118 to 2,122 counts. The first operator
sweep only reached 1,956 to 2,266 counts. The maintainer subsequently
shorted the adjacent same-column C1/ADJ header pins and powered up again.
After reset and another operator sweep, the low endpoint held at 0 and
the high endpoint held at 4,093 to 4,094 counts. A stationary middle setting
held around 1,637 to 1,640 counts. The live desktop readout helped the
operator identify the increasing direction and hold the upper endpoint.
The high endpoint differs from ideal full scale by one to two counts.
This verifies the ADC's basic ratiometric response to R7 and the shared
reference rail. Absolute voltage accuracy was not measured.
Raw logs are under `target/m9-adc-probe/`, including
`uart-2026-12-01.log` and the flashed ELF hash.

A CubeProgrammer Hot Plug register check confirmed ADC1 SQR3=11, one
regular conversion, 239.5-cycle sample time, the software-trigger setting,
and PC1 analog input mode. The configuration therefore matches the V6
potentiometer route. The maintainer also confirmed a paper seal remained
on the active buzzer and removed it before the next acoustic retest.

| Profile | ELF SHA-256 | Flash + Verify | Observed raw range |
|---|---|---|---|
| hsi-no-heap | 043957D1C95F80CA99B610330798BE48DB60482FC4FBF4FD68D864283CC922F5 | 32.77s | 0 to 4094, operator sweep |
| hsi-tlsf | 799BE24CD3BB54285F37C4B4AC9D9377CED7ADC9F6645DB4134A3810ACCB5492 | 35.85s | 4094 to 4094, pot held high |
| hse-no-heap | 858CA38629F24761CBC73A95E8589A35A1ACC4568B0DC3248145ED919BCEDE7C | 33.14s | 4094 to 4094, pot held high |
| hse-tlsf | 6A729FED596507AA7A15D0C25E42132A6CB15224D77D376C627B62523894FE66 | 36.36s | 4094 to 4094, pot held high |

The three additional profiles each calibrated and captured eight upper-endpoint samples without a conversion error. Their logs are under target/m9-adc-<profile>/.

## Verification and remaining acceptance

The workspace host suite with M9 and IPC/timer features passed 73 tests.
Host Clippy and target Release builds/Clippy for both diagnostic profiles
exited 0. ADC probe builds and target Clippy cover HSI/HSE with No Heap/TLSF.
The buzzer diagnostic also built and passed Clippy with HSE/PLL and TLSF.
GPIO and timer code remain allocation-free and use the project's Rust
MMIO and critical-section implementation.

M9 remains in progress. Acoustic retesting after seal removal, the ADC
voltage comparison, and remaining physical reliability checks are open.
