# M9 Basic Peripherals

M9 builds on the accepted M8 device registry and resource manager. The active target is the STM32F103ZET6 Elite ME V6. Firmware must support both No Heap and TLSF. DMA, advanced timer outputs and secondary platforms are outside this milestone.

| Phase | Implementation and acceptance |
|---|---|
| M9.1 | Extend the STM32F1 GPIO HAL and retain the existing DS0 behavior. Bind GPIO and its shared gate through M8. Verify mode, ownership and rollback on the host and electrical behavior on the board. |
| M9.2 | Map GPIO EXTI lines, dispatch dedicated and shared vectors through the existing interrupt layer, and publish bounded ISR-safe notifications. Verify pending-bit behavior, overflow and lifetime. |
| M9.3 | Use those notifications and existing kernel timing to debounce multiple buttons. Verify stable transitions, cancellation and tick wraparound. |
| M9.4 | Configure ADC1 clock, calibration and bounded single conversions. Compare the integer voltage estimate with bench measurements using measured reference voltage. |
| M9.5 | Add a general-purpose TIM foundation with clock-tree calculations, bounded configuration and update interrupts. |
| M9.6 | Add PWM over TIM, with a fixed timer period shared by compatible channels or an exclusive timer claim. Verify idle, 0%, 100% and measured timing. |
| M9.7 | Use GPIO for active buzzers and PWM for passive buzzers. Stop timed beeps using existing kernel timing. |
| M9.8 | Add the validation image and regression matrix. Record artifact identities, resource use and physical acceptance before marking M9 done. |

The [V6 board evidence](../boards/stm32f103ze.md#m9-routes-on-the-photographed-v6-board) identifies the three mechanical button routes, PB8 active buzzer, and PC1 potentiometer via jumper 13. The default image leaves these routes untouched. The ADC bench feature requires confirmation of the jumper and analog voltage. Physical button EXTI and debounce were verified with the documented internal pulls. The local ME reference package establishes PB8 active-high buzzer operation and the TIM3_CH2 partial-remap PWM route to DS0/PB5. See the [output bench record](../validation/M9-outputs-2026-11-30.md).

GPIO gate and configuration RMW use the Cortex-M critical section. Gates are retained on release because other drivers can share the port. The existing M8 DS0 reservation remains the active GPIO binding. EXTI register code programs EXTICR without touching MAPR and acknowledges the owned pending subset of a vector. The M9 dispatcher handles dedicated and shared EXTI vectors, with bounded notification and validation resource claims.

References [STM32F103 high-density datasheet](https://www.st.com/resource/en/datasheet/stm32f103ze.pdf), [RM0008](https://www.st.com/resource/en/reference_manual/rm0008-stm32f103xx-advanced-armbased-32bit-mcus-stmicroelectronics.pdf), and [target board notes](../boards/stm32f103ze.md).

## TIM4 internal bench probe

Build the HSI No Heap profile with `cargo build --locked --release --target thumbv7m-none-eabi -p anova-firmware --features m9-tim-probe --target-dir target/m9-tim-probe`. TIM4 runs for one 100 ms period with channel 1 set to PWM mode 1 and a 50% compare. The probe checks the counter-running, compare and update flags in that order. The channel output and timer interrupts are disabled. The probe releases the exclusive TIM4 clock gate after the check.

On 2026-11-30, the first verified image reported a premature update flag while the counter was still running. Setting URS allowed the software update to load the preloads while reserving the update flag for overflow. The revised ELF SHA-256 was `BA7FE523C15D0224E3FDE3ABB3B7D00069E568459DCB27D4AD79291F8BCFBB62`. Flash verification at 100 kHz exited 0 in 42.07 s. COM5 reported `[M9][TIM4] PASS INTERNAL_PWM CLOCK=8000000 PSC=15 ARR=49999 CCR1=25000 MID=(true, true, false) END=(false, true, true)`. Captures are `target/m9-tim-probe/uart-2026-11-30.log` and `target/m9-tim-probe/uart-urs-2026-11-30.log`.

The subsequent update-IRQ image, SHA-256 `9F162CF45416727E7E45312961BD6CB9953A0D803AE8B364EC2EBB44C3A79E8C`, passed Flash verification at 100 kHz in 48.32 s and reported the same intermediate and terminal states with `UPDATE_IRQS=1`. The ISR disables the one-shot interrupt source and leaves the update flag available for the task. Capture: `target/m9-tim-probe/uart-irq-2026-11-30.log`. This is HSI No Heap hardware evidence. HSI TLSF, HSE No Heap and HSE TLSF passed the target build only.

## PWM and buzzer output probes

The `m9-output-bench` feature exercises the documented DS0/PB5 PWM route
and active-high PB8 buzzer before entering a standalone LED loop.
It reports PB5 input readback for 0%, 25%, 50% and 100% active-low duty
and verifies the inactive-high stop. DWT samples 16 periods for intermediate
duties, referenced to the MCU's own HCLK. It then executes three timed
200-tick beeps. The default M9 workload remains available with this feature
omitted. These output probes use exclusive boot-time ownership before
the device-registry workload starts.

- Before enabling `confirmed-m9-pwm-pb6`, verify that PB6 is accessible and safe to drive push-pull on this board. The default TIM4_CH1 route needs no AFIO remap. Use a scope or logic analyzer referenced to board ground. After reset, compare the COM5 stages with the pin waveform. Expect steady low, 1 kHz at 25%, 1 kHz at 50%, steady high, then steady low on stop. Each stage lasts 2,000 ticks.
- Before enabling `confirmed-m9-beep-active-high` or `confirmed-m9-beep-active-low`, verify the PB8 input circuit, safe push-pull drive, and inactive level. Enable exactly one polarity feature. Expect an audible beep during the 200-tick interval and silence afterwards, alongside the COM5 timer-stop result.
- The passive-buzzer adapter implements the portable tone interface using TIM4 channel 1. It requires an exclusively owned, verified output route and compatible passive transducer. The on-board PB8 buzzer is active.

PB6 remains an optional route requiring separate wiring confirmation.
The [output bench record](../validation/M9-outputs-2026-11-30.md) records
actual PB5 PWM and PB8 timed-output results. Independently calibrated
waveform measurements, audible confirmation and the ADC bench voltage
comparison described in [the ADC procedure](ADC.md) remain separate evidence.
