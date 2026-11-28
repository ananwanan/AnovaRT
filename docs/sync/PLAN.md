# M6 synchronization plan

M5 is the prerequisite. The active target is the Elite ME V6. IPC and timers belong to M7.

| Stage | Work and acceptance | Status |
|---|---|---|
| M6.1 | Serialize bounded waiter registration, completion and removal with scheduler transitions | Locally verified |
| M6.2 | Nonrecursive mutex, direct handoff, task-owned guard and exit rejection | Locally verified |
| M6.3 | Recompute transitive donations and migrate ready tasks while preserving quantum | Locally verified |
| M6.4 | Counting and binary semaphores with direct grants | Locally verified |
| M6.5 | Event matching in priority and FIFO order with optional consumption | Locally verified |
| M6.6 | Tick expiry, cancellation, ISR notification and deterministic race tests | Locally verified |
| M6.7 | Host stress, linked resource checks and hardware workload across both clocks and allocator profiles | Locally verified; hardware acceptance confirmed |

A single scheduler transaction must commit a grant or an expiry exactly once.
Validate slot reuse, interrupt mask restoration and flash recovery before
hardware acceptance. Keep the existing M5 scheduler and PendSV bridge.

[Design and API](OVERVIEW.md) · [Local evidence](../validation/M6-local-2026-11-29.md) · [Board procedure](../validation/M6-hardware-template.md)
