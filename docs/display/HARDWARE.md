# Elite ME V6 LCD and touch identification

The Three Blue Whales Elite ME V6 schematic establishes the routes on the
board's 2×17 TFT connector. The LCD module schematic, the bench module
markings and a controller readback are still needed to select a controller
and enable its BSP binding. The current M11 firmware leaves this connector
untouched.

## Evidence

| Source | What it establishes |
| --- | --- |
| `原理图_STM32F103ZET6精英ME_V6.pdf`, revision V6 dated 2021-11-18, schematic sheet 1, grid F6–G7 for TFTLCD and A1–D4 for U1 | The connector signals, voltages and MCU pins below. SHA-256 `B2FBD0871114B25BC72B64F105EF8C82C48B345A53B8BF34C720E260CB419A79`. |
| `精英ME-V6+280.jpg` from the [vendor package](../boards/stm32f103ze.md#local-reference-package-and-output-routes) | The stock photo shows an attached module marked `2.80_LCD_TFT_FSMC_TOUCH`. The photo shows the front of the module. SHA-256 `4D99CA4BB32EFD4C7EA5BD82EE762CCA3FDEB8247DCDD501342A4B282E2467DA`. |
| `实验13 TFTLCD显示实验-2X17针FSMC屏/README.TXT` and `HARDWARE/LCD/lcd.{c,h}` in `精英ME 标库例程_库函数` | The demo uses FSMC NE4 and A10 for several module sizes. Its source handles multiple LCD controllers, including ILI9341 and SSD1963, and sets PB0 high for the example backlight. README SHA-256 `3ECE80DDAEC07504F7625F5DB9BDA7764465FD7F8152C1CDBB191C6094A50C08`. |
| `实验26 触摸屏实验-2X17针FSMC屏/README.TXT` and `HARDWARE/TOUCH/touch.{c,h}` in `精英ME 标库例程_库函数` | The demo uses the listed touch nets for serial resistive touch, and also supports capacitive modules with alternate use of those nets. README SHA-256 `EF1A0C4880B3CE026A5915AA67985128449F9423F597F233EA97F9C42C2AEE98`. |
| [Experimental LCD cat demo](https://github.com/ananwanan/AnovaRT/blob/9693bbdd3c0b844de38898907aae3ee889d266c9/docs/validation/lcd-cat-demo.md) | The precursor assumed an ILI9341, 240 × 320, and active-high backlight. Its own validation record lists build and bench acceptance as pending. |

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

## Installed module checks

| Parameter | Current status | Evidence needed |
| --- | --- | --- |
| LCD controller and resolution | Unknown | Module model and PCB revision, front and rear markings, panel flex marking or manufacturer schematic, and readback where supported. |
| LCD interface and pixel format | 16-bit parallel wiring on the V6 board. Installed interface straps, pixel format, RGB/BGR order and timings are unknown. | Match module pinout and logic levels to the board and confirm the controller's format and read protocol. |
| LCD reset and backlight | `NRST` and PB0 routes verified on schematic. Module reset behavior and backlight polarity are unknown. | Match module reset, backlight control, power rails, and required current to its schematic. Confirm continuity and idle levels. |
| Touch controller and interface | Unknown | Touch IC marking or module schematic, resistive or capacitive type, serial protocol, signal polarity and pull requirements, and any remapped module pins. |
| Touch IRQ and CS | PF10 and PF11 routes verified on schematic. Installed behavior is unknown. | Confirm connector pinout, IRQ polarity and idle levels, and that PB2 stays compatible with the `BOOT1` strap through reset. |
| DMA resources and timing | Unassigned | Resolve the LCD transport and run polling measurements before claiming a channel or IRQ for LCD DMA. |

Capture photographs, part IDs, pin 1 orientation and any continuity or
scope measurements in the [M11 hardware worksheet](../validation/M11-hardware-template.md)
before enabling physical access. The board schematic also shows a separate
H1 OLED/LCD route. Record which header the actual module uses.
