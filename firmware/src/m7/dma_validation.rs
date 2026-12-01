// SPDX-License-Identifier: Apache-2.0
//! DMA1 completion through the existing scheduler event path.

use super::runtime::sync::{self, Error as WaitError};
use super::{Timeout, signals};
use anova_board::{dma, irq, usart::Usart1};
use anova_cortex_m::{interrupt, nvic::Priority};
use anova_device::{Owner, Request, Resource, ResourceManager};
use core::{
    fmt::Write,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

const CHANNEL: dma::Channel = dma::Request::Spi2Rx.channel();
const IRQ: irq::Irq = match irq::Irq::new(CHANNEL.irq()) {
    Some(irq) => irq,
    None => unreachable!(),
};
const EVENT_MASK: u32 = 0x38;
const TERMINAL: u32 = 0x0a;
const WORDS: usize = 128;
static EVENTS: AtomicU32 = AtomicU32::new(0);
static mut SOURCE: [u32; WORDS] = [0; WORDS];
static mut DESTINATION: [u32; WORDS] = [0; WORDS];

extern "C" fn enable_dma_irq(_: u32) {
    // This worker has lower priority than the controller, so it enables the
    // interrupt only after the controller actually blocks in wait_any.
    IRQ.enable();
}

extern "C" fn cancel_dma_wait(_: u32) {
    // SAFETY: Boot published the controller's ID before starting any worker.
    let owner = unsafe { (&raw const super::CONTROLLER_ID).read().unwrap() };
    sync::cancel(owner).unwrap();
}

#[unsafe(no_mangle)]
pub(super) extern "C" fn m10_dma_irq() {
    // SAFETY: Only the DMA copy validation owns this route. The task masks
    // the interrupt across all channel mutations and clears it before reuse.
    let events = unsafe { dma::DmaChannel::take_irq(CHANNEL) };
    if events != 0 {
        EVENTS.fetch_or(events, Relaxed);
        let _ = signals().event.set_from_isr(events << 2);
    }
}

pub(super) fn run(uart: &mut Option<Usart1>, event: super::EventFlags) {
    let resource = Resource::Dma(CHANNEL.resource_id());
    let mut resources = ResourceManager::<1>::new();
    resources
        .claim(Owner::SYSTEM, Request::exclusive(resource))
        .unwrap();
    let result = validate(event);
    resources.release(Owner::SYSTEM, resource).unwrap();
    if let Some(uart) = uart.as_mut() {
        let _ = writeln!(
            uart,
            "[M10] DMA IRQ {} {result:?} remaining_claims={}\r",
            if result.is_ok() { "PASS" } else { "FAIL" },
            resources.len()
        );
    }
}

fn validate(event: super::EventFlags) -> Result<(), dma::Error> {
    let source = (&raw mut SOURCE).cast::<u32>();
    let destination = (&raw mut DESTINATION).cast::<u32>();
    // SAFETY: This startup validation is the sole caller and holds the
    // channel claim. RCC enabled DMA1 before scheduler startup.
    let mut channel = unsafe { dma::DmaChannel::from_claim(CHANNEL) };
    let config = dma::Config {
        direction: dma::Direction::Copy,
        width: dma::Width::Word,
        memory_increment: true,
        peripheral_increment: true,
        circular: false,
        priority: dma::Priority::Low,
        interrupts: true,
        half_interrupt: true,
    };
    for (round, seed) in [0x5555_5555_u32, 0xaaaa_aaaa, 0x1234_5678, u32::MAX, 0]
        .into_iter()
        .enumerate()
    {
        let pattern = |i: usize| seed ^ i as u32;
        // SAFETY: The buffers have static lifetime. The channel is quiescent
        // and only this validation accesses the buffers.
        unsafe {
            for i in 0..WORDS {
                source.add(i).write(pattern(i));
                destination.add(i).write(!pattern(i));
            }
        }
        event.clear(EVENT_MASK).unwrap();
        if event.wait_any(TERMINAL << 2, true, Timeout::NoWait) != Err(WaitError::WouldBlock) {
            return Err(dma::Error::Transfer);
        }
        let started = interrupt::critical_section(|| {
            EVENTS.store(0, Relaxed);
            IRQ.clear_pending();
            IRQ.set_priority(Priority::new(3).unwrap());
            // SAFETY: The copy exclusively uses the two static buffers and
            // there is no IRQ access until after channel programming.
            unsafe { channel.start(&config, WORDS, destination as u32, source as u32) }?;
            Ok(())
        });
        started?;
        let worker = match round {
            0 => Some(super::spawn(0, 4, cancel_dma_wait, 0)),
            1 => None,
            _ => Some(super::spawn(0, 4, enable_dma_irq, 0)),
        };
        let timeout = Timeout::Ticks(if round == 1 { 2 } else { 100 });
        let wait = event.wait_any(TERMINAL << 2, true, timeout);
        let events = interrupt::critical_section(|| {
            IRQ.disable();
            let events = EVENTS.load(Relaxed) | channel.events();
            let stopped = channel.stop();
            IRQ.clear_pending();
            if stopped.is_err() {
                // Retain the DMA claim and never access its buffers again.
                anova_cortex_m::halt();
            }
            events
        });
        if let Some(worker) = worker {
            super::reclaim(worker);
        }
        event.clear(EVENT_MASK).unwrap();
        if round < 2 {
            let expected = if round == 0 {
                WaitError::Cancelled
            } else {
                WaitError::Timeout
            };
            if wait != Err(expected) || EVENTS.load(Relaxed) != 0 {
                return Err(dma::Error::Transfer);
            }
            continue;
        }
        if wait.is_err() {
            return Err(dma::Error::Timeout);
        }
        if events & 8 != 0 {
            return Err(dma::Error::Transfer);
        }
        if events & 2 == 0 {
            return Err(dma::Error::Transfer);
        }
        if events & 4 == 0 || EVENTS.load(Relaxed) & TERMINAL == 0 {
            return Err(dma::Error::Transfer);
        }
        for i in 0..WORDS {
            // SAFETY: The channel is stopped and the destination stays valid.
            if unsafe { destination.add(i).read_volatile() } != pattern(i) {
                return Err(dma::Error::Transfer);
            }
        }
    }
    Ok(())
}
