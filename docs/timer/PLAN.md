# M7 software timer design plan

Use a sixteen-entry manager with generation-checked handles, one latched event per timer and a round-robin claim cursor. SysTick advances deadlines from the prior scheduled phase and wakes a statically allocated priority-zero task. The service occupies one existing scheduler slot and uses a 1 KiB aligned PSP stack. Limit dispatch to one callback per delivered tick to give other priorities opportunities to run. Callbacks must return promptly and may only use immediate IPC and synchronization operations.

Run host race and model checks before linking STM32 No Heap and TLSF profiles. Check validation ELF layout and report actual deltas from M6. DWT captures elapsed cycles between defined boundaries on the board. Physical timing, stack watermarks, both clocks, IRQ behavior and stress require board evidence. Device drivers and secondary targets are outside M7.
