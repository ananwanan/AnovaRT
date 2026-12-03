// SPDX-License-Identifier: Apache-2.0
#![no_std]

#[cfg(target_os = "none")]
mod mmio;

#[cfg(any(target_os = "none", test))]
pub mod gpio;

#[cfg(any(target_os = "none", test))]
pub mod rcc;

pub mod usart;

#[cfg(target_os = "none")]
core::arch::global_asm!(include_str!("vectors.s"));

pub mod irq;

#[cfg(any(target_os = "none", test))]
pub mod exti;

pub mod timer;

#[cfg(any(target_os = "none", test))]
pub mod adc;

pub mod dma;
#[cfg(target_os = "none")]
pub mod fsmc;
pub mod i2c;
#[cfg(target_os = "none")]
pub mod poll;
pub mod spi;
