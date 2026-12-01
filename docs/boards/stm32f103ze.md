# Primary and only active target board: Three Blue Whales Elite ME V6

STM32F103ZET6, Cortex-M3, 512 KiB Flash (0x08000000), 64 KiB SRAM (0x20000000), up to 72 MHz. Target: thumbv7m-none-eabi. Refer to the ST datasheet https://www.st.com/resource/en/datasheet/stm32f103ze.pdf and RM0008.

The maintainer reported a working ST-Link V2.1 SWD connection and a standalone LED demo using DS0 on PB5 and DS1 on PE5 in push-pull mode. The BSP drives DS0 on PB5 in 2 MHz push-pull mode with active-low polarity. It preloads the inactive latch before enabling the output. The maintainer reported that [M0 repository firmware passed hardware acceptance](../validation/M0-2026-11-28.md). BOOT0 low selects Flash boot.

M1 uses the following operator-confirmed configuration inputs. The maintainer reported successful hardware acceptance on the tested board. [Hardware acceptance record](../validation/M1-2026-11-28.md)

| Input | Firmware behavior |
|---|---|
| `confirmed-hse-8mhz` | Selects an 8 MHz crystal in oscillator mode, HSE ×9 PLL and 72/72/36/72 MHz SYSCLK/HCLK/PCLK1/PCLK2. Verify the crystal marking or schematics for this revision, or measure it, before enabling. With the feature omitted the clock is nominal 8 MHz HSI. |
| `confirmed-usart1` | Enables the STM32F103 default mapping (PA9 TX alternate push-pull, PA10 RX floating input), 115200 8N1 and no flow control. Confirm the routing and that PA9 can be driven. Identify the actual header, level shifter or VCP connection and isolation jumpers. With the feature omitted firmware leaves PA9/PA10 untouched. |

The MCU data sheet establishes the default pin functions. Continuity, board documentation or measurements must establish the PCB connection and signal levels. Windows enumeration of an ST-Link VCP does not establish its MCU-side routing. See [ST RM0008](https://www.st.com/resource/en/reference_manual/rm0008-.pdf) and the [M1 bench procedure](../TESTING.md#m1-hardware-acceptance).

Verify module identity, pinout and electrical requirements before enabling
physical LCD or touch access. See the [M11 connector evidence](#m11-lcd-and-touch-routes).
Confirm whether original firmware requires backup before flashing.

This board is the only current development, build, flash, debug and hardware acceptance target. See [platform support policy](README.md). Deferred boards do not change the STM32 resource budget or acceptance requirements.

## M9 routes on the photographed V6 board

Maintainer-supplied front and rear photographs identify the PCB as Elite ME V6 SN2308 and the installed MCU as STM32F103ZET6. The following evidence is from the silkscreen. It establishes the labeled routes. Electrical measurements remain part of acceptance.

| Function | Route | Bench confirmation |
|---|---|---|
| WKUP | PA0 / EXTI0 | Internal pull-down, active high; physical EXTI and debounce verified on 2026-11-30. |
| KEY0 | PE4 / EXTI4 | Internal pull-up, active low; physical EXTI and debounce verified on 2026-11-30. |
| KEY1 | PE3 / EXTI3 | Internal pull-up, active low; physical EXTI and debounce verified on 2026-11-30. |
| BEEP | PB8, active buzzer through Q3 | V6 schematic confirms active high and inactive low. Pin readback verified. The acoustic test failed after seal removal and direct GPIO drive. |
| Potentiometer | PC1 via jumper 13 / ADC1_IN11 | V6 R7 shares 3V3/GND with the reference rail. C1/ADJ shorted; operator sweep reached 0 to 4094. Absolute voltage comparison remains open. |
| DS0 / DS1 | PB5 / PE5 | DS0 has prior active-low validation. DS1 polarity awaits measurement. PB5 is also labeled wireless MOSI. |
| TPAD | PA1 via jumper 12 | Capacitive touch pad, separate from the three mechanical buttons. |
| USART1 and SWD | Jumpers 2-3 for ST-Link VCP, 4-5 for SWD | Keep the existing console and SWD assignments. |

## Local reference package and output routes

The maintainer supplied the complete board documentation directory on
2026-12-01 at `E:/AppDownload/STM32/【三只蓝鲸】精英ME STM32F103Z`.
The V6-specific schematic, `原理图_STM32F103ZET6精英ME_V6.pdf`, has SHA-256
`B2FBD0871114B25BC72B64F105EF8C82C48B345A53B8BF34C720E260CB419A79`.
Its first page identifies revision V6, dated 2021-11-18, and establishes
the following circuit details.

- PB8 drives Q3 (S8050) through R106 (120 ohms), with R312 (10 kilohms) pulling the base to ground. Q3 is the low-side switch for the active buzzer supplied by 3V3. PB8 high enables the buzzer and low is inactive.
- R7 is a 100-kilohm potentiometer between 3V3 and GND, with its wiper on ADJ. The connector places ADJ beside PC1 for the photographed jumper-13 link.
- VDDA and VREF+ share the ADC-side node of R01 (0 ohms to 3V3). VREF- and VSSA use board GND. R7 is a 100 kΩ potentiometer across 3V3 and GND. Measure the ADC-side R01 pad and a verified GND point to establish the actual reference span. The adjacent PC1 and ADJ pins on the lower right header expose the input with jumper 13 installed.
- J20 pin 10 is a PB8 measurement point if fitted. The [M9 hardware procedure](../validation/M9-hardware-template.md) lists the downstream R106, Q3 and buzzer measurement points.
- PB6 is also connected to the 24C02 EEPROM's SCL. The verified PB5 LED PWM route avoids an unnecessary output test on this shared I2C connection.

The [2026-12-01 diagnosis](../validation/M9-diagnostics-2026-12-01.md)
records direct PB8 and ADC checks against this schematic.

On 2026-11-30 the local archive
`D:/User/Documents/CodeSpace/精英ME 标库例程_库函数.rar` was inspected.
Its SHA-256 is `FB1E5196670328B9FA45E8F011E15E19DA4017BF0D7008FF6737312A95064C8F`.
The top-level directory is `精英ME 标准例程_库函数`.

- `实验2 蜂鸣器实验/HARDWARE/BEEP/beep.c` configures PB8 push-pull and explicitly sets it low to turn the buzzer off. Its main program alternates low and high. Together with this board's PB8 BEEP label, this establishes the active-high bench configuration.
- `实验9 PWM输出实验/README.TXT` identifies DS0 on PB5 and TIM3_CH2 partial remap for LED brightness. The AnovaRT bench uses this already-verified LED route.
- ST RM0008 section 9.4.2 places TIM3_REMAP in MAPR bits 11:10. Value 2 selects channel 2 on PB5. The remap writer preserves the other fields and explicitly keeps full SWJ enabled because SWJ_CFG readback is undefined.
- The package's ADC example instead uses PA1 and mentions older board details. It does not establish the V6 jumper-13 PC1 potentiometer voltage or the actual reference voltage. The photographed V6 labels remain the routing evidence for that input.

The package provides board configuration evidence. Its example implementations
were inspected without copying them into AnovaRT. The timer and waveform
validation use the project's own Rust MMIO implementation. See the
[output bench record](../validation/M9-outputs-2026-11-30.md) for results.

## M10 bus routes

The V6 schematic shows 25Q128 U6 on SPI2 with PB12 CS, and 24C02 U8 on PB6/PB7. There is a shared SPI2 route to the wireless header. See [M10 bus resources](../buses/OVERVIEW.md) for the pin and DMA table, and the [hardware worksheet](../validation/M10-hardware-template.md) for board checks.

The scheduled SPI2 profile uses the fitted U6 and requires the wireless
header disconnected. Scheduled I2C1 is an explicit additional feature.
Confirm external 3.3 V pull-ups and released-high PB6/PB7 before using it
on the board.

## M11 LCD and touch routes

The revision V6 schematic shows a 2×17 TFT connector routed to 16-bit
FSMC with PG12/NE4 for chip select, PG0/A10 for register select, PD5 and
PD4 for write and read, PB0 for backlight control, and the board `NRST`
for reset. The touch signals reach PB1, PB2, PF9, PF10 and PF11. PB2 also
serves as `BOOT1`. The PA1 touch pad is a separate circuit.

The controller identities, resolution, backlight polarity and the
installed module's interface are still open. Current M11 firmware uses
software test fixtures and leaves the connector untouched. The
[hardware identification record](../display/HARDWARE.md) contains the
complete pinout, source evidence and module details needed for a binding.
