/* SPDX-License-Identifier: Apache-2.0 */
.syntax unified
.thumb
.section .text.m2_vectors,"ax",%progbits

/* Tail branches preserve EXC_RETURN. The hardware frame is 8-byte aligned
   by CCR.STKALIGN for returning handlers that use the Rust ABI. */
.global m2_external_dispatch
.thumb_func
m2_external_dispatch:
.if {m4}
    cmp r0, #{high}
    beq.w m4_irq
.endif
.if {test_irq}
    cmp r0, #{low}
    beq.w {low_handler}
    cmp r0, #{high}
    beq.w {high_handler}
.endif
.if {m10_shared_bus}
    cmp r0, #14
    blo 1f
    cmp r0, #17
    bls.w m10_bus_dma_irq
1:
.elseif {m10_dma_irq}
    cmp r0, #14
    beq.w m10_dma_irq
.endif
.if {m10_shared_i2c}
    cmp r0, #32
    beq.w m10_bus_i2c_error_irq
.endif
 .if {m9}
    cmp r0, #6
    beq.w m9_exti_irq
    cmp r0, #9
    beq.w m9_exti_irq
    cmp r0, #10
    beq.w m9_exti_irq
    cmp r0, #23
    beq.w m9_exti_irq
    cmp r0, #30
    beq.w m9_tim4_irq
    cmp r0, #40
    beq.w m9_exti_irq
.endif
    b m2_fault_entry

.global m2_svc
.thumb_func
m2_svc:
    b {svc}

.global m2_pendsv
.thumb_func
m2_pendsv:
    b {pendsv}

.global m2_systick
.thumb_func
m2_systick:
    b {systick}
