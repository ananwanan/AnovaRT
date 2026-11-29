// SPDX-License-Identifier: Apache-2.0
//! STM32F103 GPIO EXTI line mapping and bounded shared-vector acknowledgement.

use crate::{gpio::Pin, irq::Irq};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Rising,
    Falling,
    Both,
}

impl Edge {
    const fn triggers(self) -> (bool, bool) {
        match self {
            Self::Rising => (true, false),
            Self::Falling => (false, true),
            Self::Both => (true, true),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line(u8);

impl Line {
    pub const fn new(number: u8) -> Option<Self> {
        if number < 16 {
            Some(Self(number))
        } else {
            None
        }
    }

    pub const fn from_pin(pin: Pin) -> Self {
        Self(pin.number())
    }

    pub const fn irq(self) -> Irq {
        let number = match self.0 {
            0..=4 => 6 + self.0,
            5..=9 => 23,
            _ => 40,
        };
        Irq::new(number).unwrap()
    }

    const fn bit(self) -> u32 {
        1 << self.0
    }

    const fn mapping(self) -> (usize, u32) {
        (self.0 as usize / 4 * 4, (self.0 as u32 % 4) * 4)
    }

    const fn group(self) -> u32 {
        match self.0 {
            0..=4 => self.bit(),
            5..=9 => 0x03e0,
            _ => 0xfc00,
        }
    }
}

const fn active_lines(pending: u32, enabled: u32, owned: u32, member: Line) -> u32 {
    pending & enabled & owned & member.group()
}

#[cfg(target_os = "none")]
mod hardware {
    use super::*;
    use crate::mmio;
    use anova_cortex_m::{interrupt::critical_section, nvic::Priority};

    const AFIO_EXTICR1: usize = 0x4001_0008;
    const RCC_APB2ENR: usize = 0x4002_1018;
    const IMR: usize = 0x4001_0400;
    const RTSR: usize = IMR + 8;
    const FTSR: usize = IMR + 12;
    const SWIER: usize = IMR + 16;
    const PR: usize = IMR + 20;

    fn update(address: usize, mask: u32, set: bool) {
        // SAFETY: All callers supply aligned RCC/EXTI registers and hold PRIMASK.
        unsafe {
            let bits = mmio::read(address) & !mask;
            mmio::write(address, bits | if set { mask } else { 0 });
        }
    }

    /// An owned GPIO EXTI route. The caller owns the IRQ group dispatcher.
    pub struct Exti(Line);

    impl Exti {
        /// # Safety
        /// Own the pin, its EXTI line and the relevant AFIO fields. The pin must
        /// already be safely configured. Coordinate NVIC group ownership with
        /// all other routes in the same vector. Do not use from NMI or HardFault.
        pub unsafe fn configure(pin: Pin, edge: Edge) -> Self {
            let line = Line::from_pin(pin);
            let bit = line.bit();
            critical_section(|| {
                update(IMR, bit, false);
                update(RCC_APB2ENR, 1, true);
                let (offset, shift) = line.mapping();
                // SAFETY: This line selects one field of a clocked EXTICR;
                // PR accepts a write-one-to-clear mask.
                unsafe {
                    let _ = mmio::read(RCC_APB2ENR);
                    let address = AFIO_EXTICR1 + offset;
                    let fields = mmio::read(address) & !(0xf << shift);
                    mmio::write(address, fields | (u32::from(pin.port().index()) << shift));
                }
                let (rising, falling) = edge.triggers();
                update(RTSR, bit, rising);
                update(FTSR, bit, falling);
                // SAFETY: Clear only this line after changing its route and edges.
                unsafe { mmio::write(PR, bit) };
            });
            Self(line)
        }

        /// Enable dispatch for the group. The dispatcher must already be installed.
        ///
        /// # Safety
        /// The caller controls this NVIC group and has selected a priority
        /// compatible with every handler using it.
        pub unsafe fn enable_vector(&self, priority: Priority) {
            let irq = self.0.irq();
            irq.set_priority(priority);
            irq.enable();
        }

        pub fn mask(&mut self, masked: bool) {
            critical_section(|| update(IMR, self.0.bit(), !masked));
        }

        pub fn pending(&self) -> bool {
            // SAFETY: PR is a readable EXTI register and this route owns its line.
            unsafe { mmio::read(PR) & self.0.bit() != 0 }
        }

        pub fn clear_pending(&mut self) {
            // SAFETY: W1C clears only the owned line.
            unsafe { mmio::write(PR, self.0.bit()) };
        }

        /// Acquire a masked route driven only by SWIER.
        ///
        /// # Safety
        /// Own this line and coordinate its interrupt vector. No GPIO or AFIO
        /// configuration is required because hardware edge detection stays off.
        pub unsafe fn software_only(line: Line) -> Self {
            let mut route = Self(line);
            critical_section(|| {
                update(IMR, line.bit(), false);
                update(RTSR, line.bit(), false);
                update(FTSR, line.bit(), false);
                route.clear_pending();
            });
            route
        }

        pub fn trigger(&mut self) {
            critical_section(|| update(SWIER, self.0.bit(), true));
        }

        pub fn release(mut self) {
            critical_section(|| {
                let bit = self.0.bit();
                update(IMR, bit, false);
                update(RTSR, bit, false);
                update(FTSR, bit, false);
                self.clear_pending();
            });
        }
    }

    /// Take one snapshot of owned, unmasked pending lines in this vector.
    /// Multiple edges on a line can coalesce in its hardware pending bit.
    ///
    /// # Safety
    /// Call from the installed group handler with the live dispatched line mask.
    /// Route publication and release must serialize against this handler.
    pub unsafe fn take_pending(member: Line, owned: u16) -> u16 {
        // SAFETY: PR and IMR are aligned EXTI registers. W1C acknowledges only
        // the intersection that this group handler is about to dispatch.
        unsafe {
            let active = active_lines(mmio::read(PR), mmio::read(IMR), u32::from(owned), member);
            if active != 0 {
                mmio::write(PR, active);
            }
            active as u16
        }
    }
}

#[cfg(target_os = "none")]
pub use hardware::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_dedicated_and_shared_vectors() {
        for (line, irq, register, shift) in [
            (0, 6, 0, 0),
            (4, 10, 4, 0),
            (5, 23, 4, 4),
            (9, 23, 8, 4),
            (10, 40, 8, 8),
            (15, 40, 12, 12),
        ] {
            let line = Line::new(line).unwrap();
            assert_eq!(line.irq().number(), irq);
            assert_eq!(line.mapping(), (register, shift));
        }
        assert_eq!(Line::new(16), None);
    }

    #[test]
    fn selects_only_owned_unmasked_pending_lines_from_the_group() {
        let member = Line::new(5).unwrap();
        assert_eq!(active_lines(0xffff, 0xff7f, 0xffdf, member), 0x0340);
        assert_eq!(active_lines(0x0480, 0xff7f, 0xffff, member), 0);
    }

    #[test]
    fn encodes_both_trigger_registers() {
        assert_eq!(Edge::Rising.triggers(), (true, false));
        assert_eq!(Edge::Falling.triggers(), (false, true));
        assert_eq!(Edge::Both.triggers(), (true, true));
    }
}
