# M8 device model plan

M8 depends on the accepted M7 scheduler, synchronization, queues and timers.
The baseline is 61dfbf48bb750bd50a0ca7b8127c092bf9c1a634, matching remote dev.
The M7 HSE TLSF ELF occupies 75,992 bytes of Flash and 19,952 bytes of
.data plus .bss. Its PSP backing totals 8,704 bytes. MSP and emergency
stacks each reserve 4 KiB and TLSF reserves 12 KiB.

| Stage | Scope and prerequisite | Acceptance method | Status |
| --- | --- | --- | --- |
| M8.1 | Portable types after M7 | Host name and generation boundaries | In progress |
| M8.2 | Fixed registry after M8.1 | Host snapshots, lookup, reuse and exhaustion | In progress |
| M8.3 | Resource transactions after M8.1 | Host conflict, boundary and rollback tests | In progress |
| M8.4 | Driver loans after M8.2–3 | Host state and cleanup failure tests | In progress |
| M8.5 | Character and output interfaces after M8.4 | Host I/O contract tests | In progress |
| M8.6 | Board adapters after M8.5 | STM32 build, LED, USART1 echo and contention | In progress |
| M8.7 | Validation after M8.6 | Host, ELF, four board profiles and reliability checklist | In progress |

Start with eight devices and 32 claim records on the board. Keep the combined
static delta below 4 KiB and Flash delta below 16 KiB. Keep all prior stack
and heap reservations and reuse the existing M7 tasks. The local ELF record
will establish the actual sizes. Measure masked metadata separately from
driver operations on the board. Risks include stack headroom, ISR access,
resource aliasing and competition with the early USART logger.

Scope is exclusive opens and Thread Mode device operations. New peripheral
drivers, dynamic loading, file systems and secondary boards are outside M8.
