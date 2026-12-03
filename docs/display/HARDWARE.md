# Elite ME V6 LCD and touch identification

The Three Blue Whales Elite ME V6 schematic and the maintainer's module
photos agree on the 2×17 TFT connector. The installed PCB is an ALIENTEK
`TFTLCD MODULE V2.3` marked `2.8'/2.4' LCD MODULE`. The maintainer
confirmed that the module is seated at the `CS/RS` end with power
restored. The PCB legend covers two panel sizes. The LCD controller sits
under the display and the rear U1 marking is unreadable in the photo.
Default M11 profiles leave the connector untouched.

## Evidence

| Source | What it establishes |
| --- | --- |
| `原理图_STM32F103ZET6精英ME_V6.pdf`, revision V6 dated 2021-11-18, schematic sheet 1, grid F6–G7 for TFTLCD and A1–D4 for U1 | The connector signals, voltages and MCU pins below. SHA-256 `B2FBD0871114B25BC72B64F105EF8C82C48B345A53B8BF34C720E260CB419A79`. |
| `精英ME-V6+280.jpg` from the [vendor package](../boards/stm32f103ze.md#local-reference-package-and-output-routes) | The stock photo shows an attached module marked `2.80_LCD_TFT_FSMC_TOUCH`. The photo shows the front of the module. SHA-256 `4D99CA4BB32EFD4C7EA5BD82EE762CCA3FDEB8247DCDD501342A4B282E2467DA`. |
| `实验13 TFTLCD显示实验-2X17针FSMC屏/README.TXT` and `HARDWARE/LCD/lcd.{c,h}` in `精英ME 标库例程_库函数` | The demo uses FSMC NE4 and A10 for several module sizes. Its source handles multiple LCD controllers, including ILI9341 and SSD1963, and sets PB0 high for the example backlight. README SHA-256 `3ECE80DDAEC07504F7625F5DB9BDA7764465FD7F8152C1CDBB191C6094A50C08`. |
| `实验26 触摸屏实验-2X17针FSMC屏/README.TXT` and `HARDWARE/TOUCH/touch.{c,h}` in `精英ME 标库例程_库函数` | The demo uses the listed touch nets for serial resistive touch, and also supports capacitive modules with alternate use of those nets. README SHA-256 `EF1A0C4880B3CE026A5915AA67985128449F9423F597F233EA97F9C42C2AEE98`. |
| [Experimental LCD cat demo](https://github.com/ananwanan/AnovaRT/blob/9693bbdd3c0b844de38898907aae3ee889d266c9/docs/validation/lcd-cat-demo.md) | The precursor assumed an ILI9341, 240 × 320, and active-high backlight. Its own validation record lists build and bench acceptance as pending. |
| Maintainer front photo, `IMG_20261202_013434_10656.jpg` | ALIENTEK face and 2×17 header. SHA-256 `185EAC11D987B9335A6C9E64FF03B993C0BFFFC3C076F50371C895D4D700A2BC`. |
| Maintainer rear photo, `IMG_20261202_013440_10657.jpg` | V2.3 PCB, panel-family marking, connector and installed resistors. R1 marked `0` is present on the `L` side of the `8/16BIT` selector and R2 is open. R3 marked `0` is present on the `3V` side of `BACK LIGHT` and R4 is open. SHA-256 `09B15F62BFF7E31E84B55263449AB4FED4A16720192B85EADC61F21B9DBC38B0`. |
| [ALIENTEK STM32F1 guide, §18.1.1, figures 18.1.1.2–3](https://xuanxuanblingbling.github.io/assets/attachment/stm32/STM32F1%E5%BC%80%E5%8F%91%E6%8C%87%E5%8D%97-%E5%BA%93%E5%87%BD%E6%95%B0%E7%89%88%E6%9C%AC_V3.1.pdf#page=269) | Manufacturer-authored drawing for the 2×17 family, showing a 16-bit 8080 bus, VDD 3.3 V, XPT2046, shared reset and an active-high transistor backlight input. The IM0 option depends on the panel flex wiring. Values in the drawing describe the referenced PCB revision. |
| [ALIENTEK 2.8-inch module page](https://www.openedv.com/docs/modules/lcd/2.8-TFT%20LCD-320240.html) and [ATK-MD0280 manufacturer reference](https://github.com/openedv/LCD-module_2.8-inch_ATK-MD0280) | The 2.8-inch family uses 240 × 320 and RGB565. The newer reference lists ILI9341 or ST7789, and HR2046, on a 32-pin FPC variant. Choosing the controller for the photographed 2×17 PCB requires a board measurement. |

The original manufacturer documents specify what each candidate can do.
The Ilitek ILI9341 supports 240 × 320 and a 16-bit 8080 bus. TI's TSC2046
is an example of a resistive serial controller with a pen interrupt.
These datasheets apply if their corresponding part is identified on the
bench module. [Ilitek ILI9341 datasheet](https://robu-prod-media.s3.ap-south-1.amazonaws.com/uploads/2018/02/ILI9341_v1.11.pdf)
· [TI TSC2046 datasheet](https://www.ti.com/lit/ds/symlink/tsc2046.pdf)

## TFT connector routes

| Pins | Signal | V6 connection | Status |
| --- | --- | --- | --- |
| 1, 2 | LCD CS, RS | PG12/FSMC_NE4, PG0/FSMC_A10 | Board schematic |
| 3, 4 | LCD WR/CLK, RD | PD5/FSMC_NWE, PD4/FSMC_NOE | Board schematic |
| 5 | LCD RST | Shared board `NRST` | Board schematic. The controller needs a documented software reset or board reset. |
| 6–9 | D0–D3 | PD14, PD15, PD0, PD1 in order | Board schematic |
| 10–18 | D4–D12 | PE7–PE15 in order | Board schematic |
| 19–21 | D13–D15 | PD8, PD9, PD10 in order | Board schematic |
| 23 | BL_CTR | PB0 | Board schematic. The module's polarity has to be confirmed. |
| 24, 25, 28 | VDD, VCI, BL_VDD | 3.3 V, 3.3 V, 5 V rail | Board schematic. Verify the module's voltage and current requirements. |
| 22, 26, 27 | GND | Board ground | Board schematic |
| 29 | T_MISO | PB2, shared with `BOOT1` | Board schematic. Verify reset-time levels and module output impedance. |
| 30 | T_MOSI | PF9 | Board schematic |
| 31 | T_PEN | PF10, candidate EXTI10 input | Board schematic. IRQ polarity, pull, and electrical behavior depend on the module. |
| 32 | MO | No connection | Board schematic |
| 33, 34 | T_CS, T_SCK | PF11, PB1 | Board schematic |

For a verified 16-bit 8080 LCD on this connector, ST RM0008 maps NE4 to
FSMC Bank 1 NOR/PSRAM subbank 4 at `0x6C00_0000`. In 16-bit mode the
FSMC generates A10 from HADDR bit 11. With a module using RS low for
commands and RS high for data, aligned halfword accesses to `0x6C00_0000`
and `0x6C00_0800` select the two ports. The panel documentation supplies
read and write setup/hold times and turnarounds. Calculate the timings
for both 8 MHz HSI and 72 MHz HSE/PLL before access. [ST RM0008 §21.4–21.5](https://www.st.com/resource/en/reference_manual/rm0008-stm32f101xx-stm32f102xx-stm32f103xx-stm32f105xx-and-stm32f107xx-advanced-arm-based-32-bit-mcus-stmicroelectronics.pdf)
· [ST AN2790 §2.5–2.6](https://www.st.com/resource/en/application_note/an2790-tft-lcd-interfacing-with-the-highdensity-stm32f10xxx-fsmc-stmicroelectronics.pdf)

## Resource ownership and DMA

- A physical LCD binding needs exclusive claims for its GPIOs, FSMC
  configuration and mapped region. Clock claims must follow the board's
  existing policy. Check registry capacity for the full claim set alongside
  the console, buttons, LED and M10 devices. The board owns `NRST`.
- A physical touch binding needs GPIO, clock, and any selected EXTI and
  interrupt claims. The TFT connector's split serial pin set has no match
  in the available hardware SPI routes, including the M10 SPI2 path for
  NOR and the wireless header. A verified module on those serial nets
  would need a bounded GPIO transport. A verified module with a separate
  hardware bus route can use the applicable M10 shared-bus infrastructure
  after that route and its electrical requirements have been established.
  If the module requires the existing I2C1 route, its still-open pull-up
  and released-high level checks also gate board testing.
  [M10 bus routes](../buses/OVERVIEW.md#mcu-and-board-routing)
  · [M10 hardware evidence](../validation/M10-shared-bus-2026-12-02.md)
- ST demonstrates memory-to-FSMC DMA on high-density STM32F103.
  The M10 `Direction::Copy` checks both endpoints against SRAM, and no
  dedicated FSMC request appears in the current DMA HAL. DMA remains
  unassigned and untested for M11. A verified LCD DMA path would extend
  that HAL with a checked fixed halfword destination and use M10's
  channel ownership, completion, timeouts, cancellation and quarantine.
  Keep the static source reserved until channel stop is confirmed and
  split payloads to fit the 16-bit transfer count. Validate the bounded
  polling path first. [ST AN2790 §6](https://www.st.com/resource/en/application_note/an2790-tft-lcd-interfacing-with-the-highdensity-stm32f10xxx-fsmc-stmicroelectronics.pdf)
  · [M10 DMA lifetime](../buses/OVERVIEW.md#dma-lifetime)

## Installed module bench checks

Use `cargo m11-lcd-probe-run` for the opt-in LCD readback or
`cargo m11-touch-probe-run` for the opt-in 2046-family touch check. Both
commands program Flash. The touch probe waits up to 30 seconds for a
press, movement and release. The LCD probe waits 120 ms for reset
settling and reads RDDID and power mode. It tries ILI9341 ID4 only for a
matching pair of compatible RDDID replies. Both probes restore their
GPIO configuration before releasing registry claims.

The first HSI run returned `47FF` for every RDDID halfword. After the
settling delay, RDDID and power mode both returned `43FF` for every
halfword. Neither capture identified the controller. Check that VDD
pins 24 and 25 are near 3.3 V relative to ground on the fitted module
and that NRST pin 5 is high after reset. If those levels are correct,
capture CS, RS, WR and RD at the module while the probe runs to verify
the write and read cycles. These values alone cannot prove whether the
panel drove the bus.

The maintainer reported that the earlier pixel cat demonstration displayed
correctly on the same installation, with the module left in place between
runs. This establishes a working display-write baseline for that assembly.
It does not establish the controller ID or explain the later heating.
The board and module should remain unpowered pending electrical inspection.
The portable ILI9341 driver uses the documented command protocol and is
tested with a simulated transport. The opt-in `m11-lcd-demo` firmware
uses scoped registry claims and the FSMC write transport to draw text and
the pixel cat. It holds the image for five seconds, then disables the
backlight and restores the bus. The demo explicitly selects the ILI9341
protocol based on the earlier working image. The maintainer subsequently
observed the demo on the fitted panel, and both ID4 replies identified
ILI9341. See the [LCD bench record](../validation/M11-lcd-2026-12-04.md).

`cargo m11-lcd-demo-build` builds the HSI No Heap image without
connecting to the board. Strict target Clippy and ELF checks passed.
The image loads 116,244 bytes of Flash and reserves 31,368 bytes of SRAM.

The 2026-12-03 combined HSI No Heap run used source checkpoint
`22e1960`, with ELF SHA-256
`8db6e4858b95e62d7a224f8c16fee695d97a267d13d64e66ea5124e45af57fb3`.
Flash verification, reset and UART capture succeeded. The touch probe
completed its capture window without the earlier startup timeout and
reported `PENDING samples=0`. Operator contact was unconfirmed, so this
result leaves PEN and coordinate conversion unverified. Raw logs are in
`target/m11/module/combined-bench/`. The image uses 116,536 bytes of
Flash and reserves 31,368 bytes of SRAM.

| Parameter | Current status | Evidence needed |
| --- | --- | --- |
| LCD controller and resolution | ALIENTEK V2.3, 2.8/2.4-inch family. Both ID4 replies identify ILI9341. The family uses 240 × 320. | Confirm the actual visible geometry. |
| LCD interface and pixel format | Confirmed 2×17 pinout and documented 16-bit 8080 family. R1 low strap observed. | Board ID readback, configured RGB565, RGB/BGR order and timing. |
| LCD reset and backlight | `NRST` and PB0 routes verified. R3 at the 3 V selection observed. The family drawing supports active-high control. | Observe reset and backlight operation on the installed panel. |
| Touch controller and interface | 2×17 resistive module family with 2046-series SPI wiring. | Verify conversion and PEN behavior on the bench. The exact U1 marking remains unreadable. |
| Touch IRQ and CS | PF10 and PF11 routes verified on schematic. Installed behavior is unknown. | Confirm connector pinout, IRQ polarity and idle levels, and that PB2 stays compatible with the `BOOT1` strap through reset. |
| DMA resources and timing | Unassigned | Resolve the LCD transport and run polling measurements before claiming a channel or IRQ for LCD DMA. |

Capture photographs, part IDs, pin 1 orientation and any continuity or
scope measurements in the [M11 hardware worksheet](../validation/M11-hardware-template.md)
before enabling physical access. The board schematic also shows a separate
H1 OLED/LCD route. Record which header the actual module uses.
