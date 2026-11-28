# M5 real-time scheduling plan

M4 is accepted on the Elite ME V6. Its static stack loans, generational task IDs and Cortex-M3 exception bridge are the foundation. M5 passed local verification and maintainer-reported [board acceptance](../validation/M5-hardware-2026-11-28.md) on the STM32F103ZET6 track.

| Stage | Scope and acceptance | Local verification | Board verification |
|---|---|---|---|
| M5.1 | Preserve eight slots and static loans through ready, running, blocked, terminated and reclaimed states | Lifecycle, stale IDs and capacity | Exit, reuse and stack watermarks |
| M5.2 | 31 ordinary priorities and a dedicated Idle context. Bitmap lookup and intrusive FIFO queues | Queue ordering and invariants | Strict priority and same-priority ordering |
| M5.3 | Re-evaluate pending work on PendSV using M4 SVC and context frames | Scheduling policy and target link | Preempt a CPU-bound task, including IRQ wake |
| M5.4 | Five delivered 1 ms ticks per quantum | Slice and wrap tests | CPU-bound rotation and starvation |
| M5.5 | Bounded timed waits, explicit wake and atomic conditional wait | Deadline, stale ID and wake race tests | Multiple deadlines and early wake |
| M5.6 | Persistent separate Idle context with masked WFI entry | Fallback and wake tests | All ordinary tasks blocked and interrupt-driven dispatch |
| M5.7 | PRIMASK serialization, no scheduler allocations, bounded work | Deterministic and seeded state-machine tests, Clippy | Register, canary and stack checks under stress |
| M5.8 | Dedicated workload, DWT statistics and resource evidence | Build/ELF matrix and M0–M4 regressions | One million switches, both clocks/heaps, reset and standalone tests |

Dependencies follow the stage order, with M2 providing the delivered clock and M3 providing memory services. Strict fixed priority can starve lower priorities. A delayed SysTick can coalesce events. DWT statistics require a board and do not establish a hard real-time bound. Synchronization primitives, mutable task priorities, tickless operation and secondary boards are outside M5.
