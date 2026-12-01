# M10 Elite ME V6 hardware worksheet

Status for all rows is NOT_RUN. Attach raw UART, SWD and instrument logs to
the hardware record after testing.

1. Confirm Elite ME V6, STM32F103ZET6, BOOT0 low and SWD connected with common
   ground. Disconnect external modules on SPI2 and I2C1. Verify U6 marking,
   PB6/PB7 pull-ups to 3.3 V and idle-high levels. Verify the USART1 TX/RX route
   and physical COM port. Capture at 115200 8N1.
2. Preview with
   `./scripts/validation/m10-hardware.ps1 -Profile hsi-no-heap -DryRun`.
   Programming overwrites MCU Flash. After operator approval, use
   `./scripts/validation/m10-hardware.ps1 -Profile hsi-no-heap -Port COM5 -AuthorizeFlash`
   with the verified COM port. Repeat for hsi-tlsf, hse-no-heap and hse-tlsf.
3. Record the reported JEDEC bytes and compare them with the actual U6 part.
   Record both EEPROM results, DMA copy result, zero remaining claims, the
   M10 probe PASS and the M8 regression marker. Capture PB12/PB13 and PB6/PB7
   with high-impedance probes to verify CS and repeated START timing.
   The firmware sends only JEDEC ID and EEPROM address-pointer operations.
4. Record 20 SWD attaches, 5 verified programming cycles, 5 physical reset
   cycles, 5 cold starts and detached ST-Link operation. Save every failure
   and subsequent recovery with the clock/heap mode and ELF hash.
5. Record controller, service, worker, idle and main stack peaks in each
   configuration. Use 512 bytes minimum unused as the provisional controller
   PSP acceptance target. Record canary failures and retain the raw output.

Use `-DmaIrqOnly` for the memory-copy IRQ, timeout and cancel workload without
enabling SPI or I2C pins. It expects `[M10] DMA IRQ PASS` and zero remaining
claims. The capture ends on the DMA marker and does not wait for M8.

With the SPI2 wireless header disconnected and the STM32 booting from Flash,
use the following command after authorizing the Flash overwrite.

```powershell
./scripts/validation/m10-hardware.ps1 -SharedBus -Profile hsi-no-heap -Port COM5 -SwdSpeed 950 -AuthorizeFlash
```

The SPI workload issues JEDEC ID and read-only NOR data commands and ends
the capture at `[M10] SHARED BUS PASS`. It leaves the I2C1 peripheral and
its pins unused. Run the optional scheduled I2C1 profile only after
confirming external pull-ups and released-high PB6/PB7.

| Check | Result |
| --- | --- |
| SPI2 polling and DMA JEDEC ID on fitted U6 | NOT_RUN |
| I2C1 1/2/3/32-byte reads and DMA RX/TX on U8 | NOT_RUN |
| DMA1 word-copy data integrity | NOT_RUN |
| SPI loopback, 16-bit frames, long SPI DMA transfer | NOT_RUN |
| I2C fast mode, NACK, stuck-line and analog-filter recovery | NOT_RUN |
| DMA byte/halfword copy, IRQ, cancellation and fault cases | NOT_RUN |
| Resource contention, PI, task exit and wrapping deadlines | NOT_RUN |
| Stress, DWT performance and stack peaks | NOT_RUN |
| Four hardware profiles, reset, cold boot and detached operation | NOT_RUN |
