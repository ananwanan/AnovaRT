# STM32F103 buses and DMA

The HAL programs the SPI, I2C, RCC and DMA blocks. The Elite ME V6 BSP
binds peripheral, GPIO, DMA, IRQ and clock reservations. The opt-in boot
probe uses polling before the scheduler starts. The DMA-only workload
exercises memory copies using scheduler events. The shared bus workload
uses scheduled SPI2 and I2C1 devices through the M8 registry.

## MCU and board routing

| Instance | RCC gate/reset | External IRQ | Default NSS/SCK/MISO/MOSI or SCL/SDA | Remap | DMA RX/TX | V6 probe |
| --- | --- | --- | --- | --- | --- | --- |
| SPI1 | APB2 bit 12 | 35 | PA4/PA5/PA6/PA7 | PA15/PB3/PB4/PB5 | DMA1 2/3 | Disabled |
| SPI2 | APB1 bit 14 | 36 | PB12/PB13/PB14/PB15 | None | DMA1 4/5 | U6 25Q128, PB12 CS |
| SPI3 | APB1 bit 15 | 51 | PA15/PB3/PB4/PB5 | PA4/PC10/PC11/PC12 | DMA2 1/2 | Disabled |
| I2C1 | APB1 bit 21 | 31/32 | PB6/PB7 | PB8/PB9 | DMA1 7/6 | U8 24C02, expected address 0x50 |
| I2C2 | APB1 bit 22 | 33/34 | PB10/PB11 | None | DMA1 5/4 | Disabled |

DMA1 channels 1–7 use external IRQs 11–17. DMA2 channels 1–3 use
56–58, and channels 4 and 5 share IRQ 59. DMA1 and DMA2 gates are AHB
bits 0 and 1. The boot probe uses DMA1 channels 1, 4, 5, 6 and 7.
SPI2 and I2C2 cannot claim channels 4 or 5 concurrently. Scheduled SPI2
uses DMA1 channel 4 and 5 completion and error flags. The optional
I2C1 path uses channels 6 and 7 and I2C1 error IRQ 32.

The vendor V6 schematic routes the wireless header to SPI2, so leave
it disconnected during the probe. PB5 is DS0 and conflicts with default
SPI3 and remapped SPI1 MOSI. PB6 is EEPROM SCL and conflicts with the
optional PWM route. USART1 PA9/PA10 and SWD PA13/PA14 are outside the
probe. The BSP uses reset-default AFIO settings. The schematic shows
the touch signals on separate nets, parallel FSMC LCD connections and
a dedicated SDIO route. None of those routes is enabled here. Confirm
I2C pull-up population and idle/rise levels on the actual board before
running the probe.

References: vendor Elite ME V6 schematic and STM32F103ZET6 datasheet,
[RM0008](https://www.st.com/resource/en/reference_manual/rm0008-stm32f101xx-stm32f102xx-stm32f103xx-stm32f105xx-and-stm32f107xx-advanced-arm-based-32-bit-mcus-stmicroelectronics.pdf),
[ES0340](https://www.st.com/resource/en/errata_sheet/es0340-stm32f101xcde-stm32f103xcde-device-errata-stmicroelectronics.pdf),
and [AN2824](https://www.st.com/resource/en/application_note/cd00209826-stm32f10xxx-ic-optimized-examples-stmicroelectronics.pdf).

## APIs and error handling

- SPI exposes mode, bit order, divider and frame width selection. A
  `Device::transaction` borrows the bus and keeps its active-low CS asserted
  across all phases, including the final TXE/BSY check. Nested transactions on
  the same bus return Busy. Empty TX sends all-ones dummy data and empty RX
  discards frames. Nonempty TX/RX must have equal lengths. Typed in-place
  exchange is also available. Timeout, OVR and MODF clean up the controller.
  The scheduled SPI2 endpoint selects the V6 NOR on PB12. Its handle can
  be copied to other tasks. Each task gets a complete transaction under
  the same controller lock.
- I2C exposes seven-bit combined write/read, address-only probes, and separate
  DMA data phases. The receive tail distinguishes lengths 1, 2 and 3+ and masks
  interrupts around short register sequences. The probe selects an 88 kHz
  ceiling to work around ES0340 repeated START timing. The HAL calculates
  100 kHz and 400 kHz timing. Fast-mode board operation remains unverified.
  ARLO suppresses STOP. Other errors attempt bounded STOP and reset.
  The BSP may clear an initially busy bus once using open-drain GPIO, then
  reinitialize I2C. It reports stuck SCL and SDA independently. DMA receive uses
  LAST for lengths of at least two, and DMA transmit waits for BTF.
- DMA validates widths, count, increment extent, SRAM bounds and request-to-DR
  mapping. Channel MMIO uses 32-bit accesses and individual flag clears per
  ES0340. A stop disables the channel and checks EN before memory reuse.
  Circular mode is a raw configuration only. Its caller must establish buffer
  ownership, access windows and overrun handling.
- Polling uses an iteration budget before SysTick starts. In the scheduled
  path, one absolute tick deadline covers lock acquisition, bounded
  register waits and DMA completion. SPI waits for both DMA channels and
  then TXE and BSY. I2C uses TX DMA for write-only payloads and RX DMA for
  reads of two or more bytes. I2C address phases, combined-transfer write
  prefixes and short receive tails use bounded polling.

## Task ownership and cleanup

The task acquires the controller's M6 priority-inheritance mutex before
the M8 service loans the driver. PRIMASK protects registry metadata and
short IRQ route updates. The loan and lock remain with the same task
while it waits for an IRQ. A higher-priority task waiting for that lock
donates its priority while the owner is blocked on the transfer. SPI2
and I2C1 have independent locks, DMA buffers and event masks. The firmware
reserves one shared event group and one static mutex per enabled controller.
No scheduler object is allocated per transfer.

Use `SharedSpi::transfer` or `SharedI2c::write_read` from ordinary task
Thread Mode with interrupts enabled. Supply a positive timeout of at most
2³¹−1 ticks. The scheduler resolves completion, expiry and cancellation.
On failure, the HAL disables requests and stops DMA. SPI drains queued
frames before releasing CS. I2C attempts STOP or resets the controller.
An unconfirmed DMA stop or SPI recovery quarantines the slot and retains
its resources. No guard or DMA address escapes the synchronous API.
Normal task return runs after the loan and lock have been released.
A cancelled transaction may already have sent part of its payload.
Hardware cleanup has a separate bounded budget after the request expires.

Each scheduled controller has two 260-byte static DMA buffers. The caller
may pass stack buffers. The driver copies into the DMA source before arming
and copies received bytes back after successful stop and transaction
completion. The caller's receive buffer stays unchanged on error.

The in-tree target example is the opt-in firmware call in
firmware/src/m2.rs and its BSP implementation in
bsp/threebluewhale-f103ze/src/buses.rs. The SPI exchange takes an initialized
bus and device:

```rust
fn read_jedec(
    bus: &mut anova_stm32f1::spi::Spi,
    flash: &mut anova_stm32f1::spi::Device,
) -> Result<[u8; 3], anova_stm32f1::spi::Error> {
    flash.transaction(bus, |bus| {
        let mut budget = 100_000;
        let mut id = [0; 3];
        bus.transfer8(&[0x9f], &mut [], &mut budget)?;
        bus.transfer8(&[], &mut id, &mut budget)?;
        Ok(id)
    })
}
```

## DMA lifetime

The raw start interfaces are unsafe. Validated address ranges establish
hardware bounds only. The caller owns both the request source and the memory
until a successful stop, including if the handle is forgotten or its task exits.
The startup probe reserves 512 static bytes and accesses them only before
arming a channel or after confirming it has stopped. On a failed stop, the
probe halts and keeps the static buffers and claims. No channel borrows a PSP,
MSP, heap allocation or fixed-pool object. DMB orders buffer accesses around
DMA and DSB precedes the stop readback. The DMA-only workload independently
reserves 1,024 static bytes. It disables and clears both channel and NVIC
state before reuse, including after timeout and cancellation. Its timeout
and cancellation cases intentionally withhold IRQ delivery. The shared
SPI workload exercises real on-wire transfers, including expiry and
cancellation while a transfer is pending.

The M10 features reserve 4,096 bytes for the controller PSP, up from 3,072
bytes in M9. The M9 controller had eight measured bytes of headroom, and
the M10 DMA buffers are static. See the
[hardware worksheet](../validation/M10-hardware-template.md) and
[shared bus validation](../validation/M10-shared-bus-2026-12-02.md).
