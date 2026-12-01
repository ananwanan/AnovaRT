# M10 buses and DMA

M9 is closed on dev. M10 targets the Elite ME V6 and does not include storage,
display, or secondary-board drivers.

| Stage | Acceptance |
| --- | --- |
| M10.0 | Confirm MCU request mappings and board routes before enabling outputs. |
| M10.1 | Exercise SPI modes, frame widths, bounded completion and transaction ownership. |
| M10.2 | Exercise I2C address, repeated START, receive tails and fault recovery. |
| M10.3 | Validate DMA configuration, mapping, ownership and stop semantics. |
| M10.4 | Exercise SPI and I2C DMA without releasing active buffers. |
| M10.5 | Verify IRQ wake, cancellation and priority inheritance under contention. |
| M10.6 | Verify timeout cleanup, reuse and wrapping ticks. |
| M10.7 | Run four clock/heap builds, stress workloads and stack checks. |
| M10.8 | Record non-destructive board tests and hardware evidence. |

Keep MMIO in the STM32F1 HAL and pin selection in the BSP. Reuse registry
resource claims and the scheduler synchronization primitives. DMA transactions
that can suspend across task exit need independently owned backing storage.
The V6 route, I2C timing errata and M9 controller stack budget remain acceptance
risks. No board firmware is programmed without operator approval.

The V6 boot probe and DMA-only scheduler workload are implemented. The former
uses exclusive board claims and static DMA buffers. The latter exercises DMA
completion wakeup and slot reuse before the existing M7–M9 sequence.
Scheduled SPI2 and I2C1 are registered capabilities with one priority
inheritance lock and bounded DMA scratch per controller. The shared SPI
workload covers priority donation, resource release, IRQ wakeup, timeout
across tick wrap, cancellation and reuse. The I2C image builds under each
clock/heap profile. I2C physical acceptance remains held at the released-line
check. The full M10 stress and reliability matrix is still open.
See [shared bus validation](../validation/M10-shared-bus-2026-12-02.md).
