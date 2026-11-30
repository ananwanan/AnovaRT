// SPDX-License-Identifier: Apache-2.0
//! Software-triggered EXTI validation through the M7 ISR-safe queue.

use anova_board::exti::{Exti, Line, take_pending};
use anova_cortex_m::{interrupt, nvic::Priority};
use anova_device::{DeviceError, button::ButtonEvent};
use core::{
    cell::Cell,
    fmt,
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

#[cfg(feature = "m9-button-probe")]
pub(super) static BUTTON_EDGES: AtomicU32 = AtomicU32::new(0);

pub(super) enum Failure {
    Device(&'static str, DeviceError),
    Queue(&'static str, Error),
    Sleep(&'static str, runtime::Error),
    Receive(&'static str, u8, Error),
    Line(&'static str, u8, u8),
    Shared { drops: u32, pending: bool },
    MaskedPending,
    Button(u8, &'static str, Option<ButtonEvent>, Option<ButtonEvent>),
    Drain(u32, core::result::Result<[u8; 32], Error>),
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Device(stage, error) => write!(f, "stage={stage} error={error:?}"),
            Self::Queue(stage, error) => write!(f, "stage={stage} error={error:?}"),
            Self::Sleep(stage, error) => write!(f, "stage={stage} sleep={error:?}"),
            Self::Receive(stage, line, error) => {
                write!(f, "stage={stage} line={line} receive={error:?}")
            }
            Self::Line(stage, expected, actual) => {
                write!(
                    f,
                    "stage={stage} expected_line={expected} actual_line={actual}"
                )
            }
            Self::Shared { drops, pending } => {
                write!(
                    f,
                    "stage=shared expected_drops=1 drops={drops} line6_pending={pending}"
                )
            }
            Self::MaskedPending => f.write_str("stage=masked line5_pending=true expected=false"),
            Self::Button(line, stage, expected, actual) => {
                write!(
                    f,
                    "stage={stage} line={line} expected={expected:?} actual={actual:?}"
                )
            }
            Self::Drain(unexpected, queued) => {
                write!(
                    f,
                    "stage=drain unexpected_isr_errors={unexpected} queue={queued:?}"
                )
            }
        }
    }
}

type Result<T> = core::result::Result<T, Failure>;

#[unsafe(no_mangle)]
extern "C" fn m9_exti_irq(irq: u32) {
    let member = match irq {
        6 => 0,
        9 => 3,
        10 => 4,
        23 => 5,
        40 => 10,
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
        } else {
            #[cfg(feature = "m9-button-probe")]
            {
                const BUTTON_LINES: u16 = (1 << 0) | (1 << 3) | (1 << 4);
                // SAFETY: The physical probe owns these routes and enables
                // them only after the software validation releases the queue.
                let pending = unsafe { take_pending(Line::new(member).unwrap(), BUTTON_LINES) };
                BUTTON_EDGES.fetch_or(u32::from(pending), Relaxed);
            }
        }
    });
}

fn expect_line(queue: Queue, stage: &'static str, line: u8) -> Result<()> {
    let message = queue
        .receive(Timeout::Ticks(50))
        .map_err(|error| Failure::Receive(stage, line, error))?;
    (message[0] == line)
        .then_some(())
        .ok_or(Failure::Line(stage, line, message[0]))
}

fn exercise_button(queue: Queue, route: &mut Exti, line: u8) -> Result<()> {
    use anova_device::button::Button;

    const DEBOUNCE: u32 = 20;
    let mut button = Button::new(true, DEBOUNCE, false, crate::m2::ticks())
        .map_err(|error| Failure::Device("button-init", error))?;
    for (level, expected) in [(true, ButtonEvent::Pressed), (false, ButtonEvent::Released)] {
        route.trigger();
        expect_line(queue, "button-trigger", line)?;
        button.observe(level, crate::m2::ticks(), true);
        if let Some(event) = button.take_event() {
            return Err(Failure::Button(
                line,
                "button-before-delay",
                None,
                Some(event),
            ));
        }
        runtime::sleep_ticks(DEBOUNCE).map_err(|error| Failure::Sleep("button-delay", error))?;
        button.observe(level, crate::m2::ticks(), false);
        let actual = button.take_event();
        if actual != Some(expected) {
            return Err(Failure::Button(
                line,
                "button-after-delay",
                Some(expected),
                actual,
            ));
        }
    }
    Ok(())
}

fn exercise(queue: Queue, routes: &mut [Exti; 7], pass: usize) -> Result<()> {
    for (route, line) in routes.iter_mut().zip(LINES) {
        route.trigger();
        expect_line(queue, "individual-trigger", line)?;
    }

    // Latch both lines before dispatching the shared vector. The capacity-one
    // queue accepts the first notification and counts the second as dropped.
    interrupt::critical_section(|| {
        routes[3].trigger();
        routes[4].trigger();
    });
    expect_line(queue, "shared-trigger", 5)?;
    let drops = DROPPED.load(Relaxed);
    let pending = routes[4].pending();
    if drops != 1 || pending {
        return Err(Failure::Shared { drops, pending });
    }

    routes[3].mask(true);
    routes[3].trigger();
    routes[4].trigger();
    expect_line(queue, "masked-trigger", 6)?;
    // RM0008: SWIER sets PR only when the corresponding IMR bit is enabled.
    if routes[3].pending() {
        return Err(Failure::MaskedPending);
    }
    routes[3].clear_pending();
    routes[3].mask(false);
    routes[3].trigger();
    expect_line(queue, "unmasked-trigger", 5)?;
    for (route, line) in routes[..3].iter_mut().zip(LINES) {
        exercise_button(queue, route, line)?;
    }
    if cfg!(feature = "m9-acceptance") && pass == 0 {
        for index in 0..10_000 {
            let slot = index % routes.len();
            routes[slot].trigger();
            expect_line(queue, "stress-trigger", LINES[slot])?;
            if index % 64 == 63 {
                runtime::sleep_ticks(1).map_err(|error| Failure::Sleep("stress-yield", error))?;
            }
        }
        let drops = DROPPED.load(Relaxed);
        if drops != 1 {
            return Err(Failure::Shared {
                drops,
                pending: routes[4].pending(),
            });
        }
    }
    let unexpected = UNEXPECTED.load(Relaxed);
    let queued = queue.try_receive();
    (unexpected == 0 && queued == Err(Error::Empty))
        .then_some(())
        .ok_or(Failure::Drain(unexpected, queued))
}

pub(super) fn validate() -> Result<u32> {
    let queue = Queue::new(1).map_err(|error| Failure::Queue("queue-create", error))?;
    for pass in 0..2 {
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
        let result = exercise(queue, &mut routes, pass);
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
        runtime::sleep_ticks(1).map_err(|error| Failure::Sleep("between-passes", error))?;
    }
    Ok(2)
}
