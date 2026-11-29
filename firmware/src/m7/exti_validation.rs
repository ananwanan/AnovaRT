// SPDX-License-Identifier: Apache-2.0
//! Software-triggered EXTI validation through the M7 ISR-safe queue.

use anova_board::exti::{Exti, Line, take_pending};
use anova_cortex_m::{interrupt, nvic::Priority};
use anova_device::{DeviceError, Result};
use core::{
    cell::Cell,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

use super::runtime::{
    self,
    m7::{Error, Queue, Timeout},
};

const LINES: [u8; 7] = [0, 3, 4, 5, 6, 10, 11];
const OWNED: u16 = (1 << 0) | (1 << 3) | (1 << 4) | (1 << 5) | (1 << 6) | (1 << 10) | (1 << 11);
const VECTORS: [u8; 5] = [0, 3, 4, 5, 10];

struct Route(Cell<Option<Queue>>);
// SAFETY: The controller publishes the queue under PRIMASK; ISR reads use the same mask.
unsafe impl Sync for Route {}
static ROUTE: Route = Route(Cell::new(None));
static DROPPED: AtomicU32 = AtomicU32::new(0);
static UNEXPECTED: AtomicU32 = AtomicU32::new(0);

#[unsafe(no_mangle)]
extern "C" fn m9_exti_irq(exception: u32) {
    let member = match exception {
        22 => 0,
        25 => 3,
        26 => 4,
        39 => 5,
        56 => 10,
        _ => return,
    };
    interrupt::critical_section(|| {
        // SAFETY: This handler owns the listed routes while a queue is published.
        if let Some(queue) = ROUTE.0.get() {
            let mut pending = unsafe { take_pending(Line::new(member).unwrap(), OWNED) };
            while pending != 0 {
                let line = pending.trailing_zeros() as u8;
                pending &= pending - 1;
                let mut message = [0; 32];
                message[0] = line;
                match queue.try_send_from_isr(message) {
                    Ok(()) => {}
                    Err(Error::Full) => {
                        DROPPED.fetch_add(1, Relaxed);
                    }
                    Err(_) => {
                        UNEXPECTED.fetch_add(1, Relaxed);
                    }
                }
            }
        }
    });
}

fn expect_line(queue: Queue, line: u8) -> Result<()> {
    let message = queue
        .receive(Timeout::Ticks(50))
        .map_err(|_| DeviceError::Timeout)?;
    (message[0] == line).then_some(()).ok_or(DeviceError::Io)
}

fn exercise_button(queue: Queue, route: &mut Exti, line: u8) -> Result<()> {
    use anova_device::button::{Button, ButtonEvent};

    const DEBOUNCE: u32 = 20;
    let mut button = Button::new(true, DEBOUNCE, false, crate::m2::ticks())?;
    for (level, expected) in [(true, ButtonEvent::Pressed), (false, ButtonEvent::Released)] {
        route.trigger();
        expect_line(queue, line)?;
        button.observe(level, crate::m2::ticks(), true);
        if button.take_event().is_some() {
            return Err(DeviceError::Io);
        }
        runtime::sleep_ticks(DEBOUNCE).map_err(|_| DeviceError::Io)?;
        button.observe(level, crate::m2::ticks(), false);
        if button.take_event() != Some(expected) {
            return Err(DeviceError::Io);
        }
    }
    Ok(())
}

fn exercise(queue: Queue, routes: &mut [Exti; 7]) -> Result<()> {
    for (route, line) in routes.iter_mut().zip(LINES) {
        route.trigger();
        expect_line(queue, line)?;
    }

    // Latch both lines before dispatching the shared vector. The capacity-one
    // queue accepts the first notification and counts the second as dropped.
    interrupt::critical_section(|| {
        routes[3].trigger();
        routes[4].trigger();
    });
    expect_line(queue, 5)?;
    if DROPPED.load(Relaxed) != 1 || routes[4].pending() {
        return Err(DeviceError::Io);
    }

    routes[3].mask(true);
    routes[3].trigger();
    routes[4].trigger();
    expect_line(queue, 6)?;
    if !routes[3].pending() {
        return Err(DeviceError::Io);
    }
    routes[3].clear_pending();
    routes[3].mask(false);
    routes[3].trigger();
    expect_line(queue, 5)?;
    for (route, line) in routes[..3].iter_mut().zip(LINES) {
        exercise_button(queue, route, line)?;
    }
    (UNEXPECTED.load(Relaxed) == 0 && queue.try_receive() == Err(Error::Empty))
        .then_some(())
        .ok_or(DeviceError::Io)
}

pub(super) fn validate() -> Result<u32> {
    let queue = Queue::new(1).map_err(|_| DeviceError::CapacityExhausted)?;
    for _ in 0..2 {
        DROPPED.store(0, Relaxed);
        UNEXPECTED.store(0, Relaxed);
        // SAFETY: M9 reserves these EXTI lines and vectors in the device model.
        // Software-only routes leave GPIO and AFIO registers untouched.
        let mut routes = LINES.map(|line| unsafe { Exti::software_only(Line::new(line).unwrap()) });
        interrupt::critical_section(|| {
            ROUTE.0.set(Some(queue));
            for member in VECTORS {
                let irq = Line::new(member).unwrap().irq();
                irq.clear_pending();
                irq.set_priority(Priority::new(3).unwrap());
                irq.enable();
            }
            for route in &mut routes {
                route.mask(false);
            }
        });
        let result = exercise(queue, &mut routes);
        interrupt::critical_section(|| {
            for route in routes {
                route.release();
            }
            for member in VECTORS {
                let irq = Line::new(member).unwrap().irq();
                irq.disable();
                irq.clear_pending();
            }
            ROUTE.0.set(None);
        });
        result?;
        runtime::sleep_ticks(1).map_err(|_| DeviceError::Io)?;
    }
    Ok(2)
}
