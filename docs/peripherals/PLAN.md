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

The [V6 board evidence](../boards/stm32f103ze.md#m9-routes-on-the-photographed-v6-board) identifies the three mechanical button routes, PB8 active buzzer, and PC1 potentiometer via jumper 13. The default image leaves these routes untouched. The ADC bench feature requires operator confirmation of the jumper and analog voltage. Button and buzzer binding still requires electrical measurements. PWM routing and AFIO conflicts still need review.

GPIO gate and configuration RMW use the Cortex-M critical section. Gates are retained on release because other drivers can share the port. The existing M8 DS0 reservation remains the active GPIO binding. EXTI register code programs EXTICR without touching MAPR and acknowledges the owned pending subset of a vector. Vector installation, runtime notification and resource claims remain integration work.

References [STM32F103 high-density datasheet](https://www.st.com/resource/en/datasheet/stm32f103ze.pdf), [RM0008](https://www.st.com/resource/en/reference_manual/rm0008-stm32f103xx-advanced-armbased-32bit-mcus-stmicroelectronics.pdf), and [target board notes](../boards/stm32f103ze.md).
