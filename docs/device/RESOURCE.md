# Device resource ownership

The claim table tracks software ownership among cooperating code. It
provides no hardware access isolation. A resource request identifies a
canonical GPIO pin, peripheral instance, interrupt vector, DMA channel,
MMIO interval, clock gate, timer instance or timer channel. The board
normalizes aliases before constructing requests. Arbitrary semantic
aliases across resource classes require explicit board mapping.

A transaction validates the length, duplicates, internal conflicts,
existing owners and remaining capacity before inserting any record.
MMIO intervals are nonempty and half-open, with checked address
arithmetic. Overlapping MMIO conflicts, while adjoining MMIO does not.
A timer claim conflicts with a channel of that timer in either order.
Distinct channels can coexist when the board driver coordinates the
timer-wide time base. IRQ, DMA, GPIO, MMIO and peripheral claims are
exclusive. Claims for the same clock gate can share only with identical
policy IDs. Each owner occupies one record. The count is derived from
matching records. Policy 1 on this board allows shared GPIO clock gates
when all owners keep the gate enabled and preserve the upstream clock.

## Elite ME V6

| Reservation | Canonical keys |
| --- | --- |
| DS0 | Port B index 1, pin 5 and APB2 GPIOB gate bit 3. Device init acquires both. Deinit sets DS0 off, restores PB5 to floating input, retains the port clock and releases both claims. |
| Boot console | Port A index 0, pins 9 and 10, USART1 peripheral key 1, exception number 53, GPIOA gate bit 2, USART1 gate bit 14 and MMIO 0x40013800–0x40013BFF. System reservations persist for terminal output. |
| Debug and kernel | PA13, PA14, SVC 11, PendSV 14, SysTick 15, the existing M7 software-pended vector 28, and RCC, Flash, SCS, DWT, AFIO, GPIOA and GPIOB register windows. |
| Shared SPI2 | PB12–PB15, SPI2 controller and MMIO, DMA1 channels 4 and 5 and exception numbers 30 and 31. |
| Shared I2C1 | PB6/PB7, I2C1 controller and MMIO, DMA1 channels 6 and 7 and exception numbers 32, 33 and 48. |
| Future maps | Board code will validate peripheral and channel IDs as those drivers are introduced. Timer-wide IRQ and MMIO must map consistently with corresponding timer or channel claims. |

Bus drivers acquire their exclusive pins, MMIO, DMA and IRQ keys as one
registry init operation. APB1 gate keys are 0x100 plus the RCC bit, and AHB
gate keys are 0x200 plus the bit. Both buses share the GPIOB and DMA1 gate
reservations. Boot keeps those gates enabled, and cleanup stops peripheral
requests and channels before the registry releases their claims.

The M8 controller adopts the existing boot USART1 driver by move after
the M7 workload. The console exists only when the confirmed-usart1
profile initialized it. The raw boot logger has finished before adoption.
Normal M8 logging and echo use the same exclusive console handle and
driver loan. Logical close and deinit drain TX but keep USART1 configured
and system-reserved, so neither another device nor an alias can acquire
its hardware. The earlier HSI/HSE BRR calculation remains in the HAL.
PB5 is similarly handed off by move. Its GPIO configuration RMW is
serialized by the sole BSP configuration writer.

Panic and fault code keep the existing recursion guard and bounded
polling. Once execution has committed to the terminal path, the emergency
writer may use the configured USART1 independently of registry state or
scheduler liveness. No task resumes ordinary transmission after that
ownership handoff. No new ISR writes USART1 or configures RCC, SWD or
scheduler exceptions.
