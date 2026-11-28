# M6 synchronization plan

M5 is the prerequisite. The active target is the Elite ME V6. IPC and timers belong to M7.

| Stage | Work and acceptance | Status |
|---|---|---|
| M6.1 | Serialize bounded waiter registration, completion and removal with scheduler transitions | In progress |
| M6.2 | Nonrecursive mutex, direct handoff, task-owned guard and exit rejection | Planned |
| M6.3 | Recompute transitive donations and migrate ready tasks while preserving quantum | Planned |
| M6.4 | Counting and binary semaphores with direct grants | Planned |
| M6.5 | Event matching in priority and FIFO order with optional consumption | Planned |
| M6.6 | Tick expiry, cancellation, ISR notification and deterministic race tests | Planned |
| M6.7 | Host stress, linked resource checks and hardware workload across both clocks and allocator profiles | Planned |

A single scheduler transaction must commit a grant or an expiry exactly once.
Validate slot reuse, interrupt mask restoration and flash recovery before
hardware acceptance. Keep the existing M5 scheduler and PendSV bridge.
