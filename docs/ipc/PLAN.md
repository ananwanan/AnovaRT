# M7 IPC design plan

M6 is the prerequisite. Reuse its serialized wait registration, ordered waiter list, effective priorities, cancellation and completion mailbox. IPC uses permanent scheduler-owned queue handles. Each queue reserves sixteen 32-byte cells and exposes a configurable logical depth of one through sixteen. Messages are copied by value. A waiting sender retains a copy in its task slot. Delivery commits during direct handoff or insertion, and cancellation only affects an outstanding wait.

Keep ring operations constant time. Waiter selection and removal each scan at most eight task entries on the board. Preserve older buffered messages when transferring a freed cell to a waiting sender. Use the existing Cortex-M3 update transaction to pend PendSV and restore PRIMASK. Allow immediate external IRQ send only from configurable external handlers.
