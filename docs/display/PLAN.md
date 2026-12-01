# M11 display implementation and acceptance

| Work | State |
| --- | --- |
| Read V6 connector schematic and separate board and module evidence | Board routing documented. Installed module open. |
| RGB565, partial drawing, rotations, ASCII and original bitmap | Implemented and covered by host tests. |
| Registry capability and built-in diagnostic | Implemented with a synthetic controller and real M7 queue. |
| Controller probe, initialization, sleep and recovery on LCD hardware | Awaiting installed module evidence. |
| BSP resource map and HAL transport | Awaiting exact controller, interface, module voltage and timing. |
| Physical touch integration, screen calibration and DMA | Awaiting module evidence and controller-specific implementation. |
| Four-profile physical verification, stress and reliability | Pending. M10 closure is a prerequisite for M11 closure. |

The active target is the Elite ME V6 STM32F103ZET6. M11 covers direct
panel rendering and single-contact touch. The image uses bounded static
storage and read-only assets. Later milestones cover GUI composition,
Unicode, persistent calibration and other board ports.

Once confirmed, use the corresponding transport alone. For the header's
parallel path, derive timing from the panel and measured bus clock,
reserve the FSMC bank, GPIO clocks, pins and canonical MMIO windows, and
start with bounded polling. Treat the shared NRST line as a board reset.
For DMA, use validated endpoints and retain the current DMA ownership,
stop and quarantine guarantees. See [hardware evidence](HARDWARE.md)
and [M10 DMA ownership](../buses/OVERVIEW.md).
