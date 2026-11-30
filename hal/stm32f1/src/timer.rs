// SPDX-License-Identifier: Apache-2.0
//! Integer time-base and duty calculations for 16-bit STM32F103 timers.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Period {
    pub prescaler: u16,
    pub reload: u16,
}

impl Period {
    /// Choose the closest realizable period in timer input cycles.
    /// Returns None for zero or requests beyond the hardware frequency range.
    pub fn for_hz(clock_hz: u32, target_hz: u32) -> Option<Self> {
        if target_hz == 0 || target_hz > clock_hz {
            return None;
        }
        let clock = u64::from(clock_hz);
        let target = u64::from(target_hz);
        let mut closest = (
            u64::MAX,
            Self {
                prescaler: 0,
                reload: 0,
            },
        );
        for divider in 1..=65_536u64 {
            let unit = divider * target;
            let counts = ((clock + unit / 2) / unit).clamp(1, 65_536);
            let error = clock.abs_diff(unit * counts);
            if error < closest.0 {
                closest = (
                    error,
                    Self {
                        prescaler: (divider - 1) as u16,
                        reload: (counts - 1) as u16,
                    },
                );
            }
            if error == 0 || unit >= clock {
                break;
            }
        }
        Some(closest.1)
    }

    pub const fn input_cycles(self) -> u64 {
        (self.prescaler as u64 + 1) * (self.reload as u64 + 1)
    }
}

/// STM32F1 APB timer clock rule, with the divider derived from HCLK and PCLK.
pub const fn timer_clock(hclk_hz: u32, pclk_hz: u32) -> Option<u32> {
    if pclk_hz == 0 {
        return None;
    }
    match hclk_hz / pclk_hz {
        1 if hclk_hz == pclk_hz => Some(pclk_hz),
        2 | 4 | 8 | 16 if hclk_hz.is_multiple_of(pclk_hz) => pclk_hz.checked_mul(2),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Duty {
    Inactive,
    Compare(u16),
    Active,
}

impl Duty {
    /// Convert a duty in basis points to the nearest realizable setting.
    /// Forced-active covers 100% even when ARR + 1 cannot fit in CCR.
    pub const fn from_basis_points(reload: u16, duty: u16) -> Option<Self> {
        if duty > 10_000 {
            return None;
        }
        let period = reload as u32 + 1;
        let counts = (period * duty as u32 + 5000) / 10_000;
        Some(if counts == 0 {
            Self::Inactive
        } else if counts == period {
            Self::Active
        } else {
            Self::Compare(counts as u16)
        })
    }
}

/// Exclusive TIM4 access for internal time-base and channel 1 validation.
#[cfg(target_os = "none")]
pub struct Tim4 {
    _private: (),
}

#[cfg(target_os = "none")]
impl Tim4 {
    const BASE: usize = 0x4000_0800;
    const APB1_RESET: usize = 0x4002_1010;
    const APB1_ENABLE: usize = 0x4002_101c;
    const GATE: u32 = 1 << 2;
    const CR1: usize = 0x00;
    const DIER: usize = 0x0c;
    const SR: usize = 0x10;
    const EGR: usize = 0x14;
    const CCMR1: usize = 0x18;
    const CCER: usize = 0x20;
    const PSC: usize = 0x28;
    const ARR: usize = 0x2c;
    const CCR1: usize = 0x34;

    /// # Safety
    /// The caller exclusively owns TIM4, its clock gate and reset bit for the
    /// lifetime of this handle. No other context may access the timer.
    pub unsafe fn claim() -> Self {
        anova_cortex_m::interrupt::critical_section(|| {
            use crate::mmio::{read, write};
            // SAFETY: These are aligned RCC registers. PRIMASK protects
            // shared RCC updates, and the caller exclusively owns TIM4.
            unsafe {
                write(Self::APB1_ENABLE, read(Self::APB1_ENABLE) | Self::GATE);
                let _ = read(Self::APB1_ENABLE);
                write(Self::APB1_RESET, read(Self::APB1_RESET) | Self::GATE);
                write(Self::APB1_RESET, read(Self::APB1_RESET) & !Self::GATE);
            }
        });
        Self { _private: () }
    }

    /// Start one up-counting period with channel 1 in PWM mode 1.
    /// CC1E stays clear, so the bench probe never enables a pin output.
    pub fn start_internal_pwm(&mut self, period: Period, compare: u16) {
        self.start(period, Duty::Compare(compare), true, None, true);
    }

    /// Start a continuous channel 1 waveform with the selected output polarity.
    ///
    /// # Safety
    /// Own the output route and verify that its waveform and polarity are safe
    /// for all connected hardware. The caller controls GPIO and remap.
    pub unsafe fn start_pwm(&mut self, period: Period, duty: Duty, active_high: bool) {
        self.start(period, duty, false, Some(active_high), false);
    }

    /// Stop counting and force the configured channel output inactive.
    pub fn stop_pwm(&mut self) {
        self.write(Self::CR1, 0);
        self.write(Self::CCMR1, 0b100 << 4);
    }

    fn start(
        &mut self,
        period: Period,
        duty: Duty,
        one_shot: bool,
        output: Option<bool>,
        update_irq: bool,
    ) {
        // UG loads the preloads, but only overflow should set UIF in this probe.
        const URS: u32 = 1 << 2;
        const OPM: u32 = 1 << 3;
        const ARPE: u32 = 1 << 7;
        let mode = URS | ARPE | if one_shot { OPM } else { 0 };
        let (oc_mode, compare) = match duty {
            Duty::Inactive => (0b100, 0),
            Duty::Compare(value) => (0b110, value),
            Duty::Active => (0b101, 0),
        };
        self.write(Self::CR1, mode);
        self.write(Self::DIER, 0);
        self.write(Self::CCER, 0);
        self.write(Self::PSC, u32::from(period.prescaler));
        self.write(Self::ARR, u32::from(period.reload));
        self.write(Self::CCMR1, (oc_mode << 4) | (1 << 3));
        self.write(Self::CCR1, u32::from(compare));
        self.write(Self::EGR, 1);
        self.write(Self::SR, 0);
        if let Some(active_high) = output {
            self.write(Self::CCER, if active_high { 1 } else { 3 });
        }
        self.write(Self::DIER, u32::from(update_irq));
        self.write(Self::CR1, mode | 1);
    }

    /// Silence the one-shot update interrupt while leaving UIF available to
    /// the owner for verification.
    ///
    /// # Safety
    /// Call only from the installed TIM4 handler while the timer is clocked
    /// and its one-shot owner is waiting for the update interrupt.
    pub unsafe fn acknowledge_one_shot_irq() {
        // SAFETY: The caller owns the active TIM4 update interrupt.
        unsafe { crate::mmio::write(Self::BASE + Self::DIER, 0) };
    }

    pub fn state(&self) -> (bool, bool, bool) {
        // SAFETY: CR1 and SR are readable aligned TIM4 registers.
        unsafe {
            let status = crate::mmio::read(Self::BASE + Self::SR);
            let running = crate::mmio::read(Self::BASE + Self::CR1) & 1 != 0;
            (running, status & 2 != 0, status & 1 != 0)
        }
    }

    fn write(&mut self, offset: usize, value: u32) {
        // SAFETY: Callers use aligned TIM4 registers with valid writable bits.
        unsafe { crate::mmio::write(Self::BASE + offset, value) };
    }
}

#[cfg(target_os = "none")]
impl Drop for Tim4 {
    fn drop(&mut self) {
        self.write(Self::DIER, 0);
        self.stop_pwm();
        self.write(Self::CCER, 0);
        self.write(Self::SR, 0);
        anova_cortex_m::interrupt::critical_section(|| {
            // SAFETY: The handle still owns the gate, and PRIMASK protects RCC RMW.
            unsafe {
                use crate::mmio::{read, write};
                write(Self::APB1_ENABLE, read(Self::APB1_ENABLE) & !Self::GATE);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_apb_timer_clock_rule() {
        assert_eq!(timer_clock(8_000_000, 8_000_000), Some(8_000_000));
        assert_eq!(timer_clock(72_000_000, 36_000_000), Some(72_000_000));
        assert_eq!(timer_clock(72_000_000, 9_000_000), Some(18_000_000));
        assert_eq!(timer_clock(9, 4), None);
        assert_eq!(timer_clock(8, 0), None);
    }

    #[test]
    fn chooses_exact_and_inexact_periods_without_overflow() {
        assert_eq!(
            Period::for_hz(72_000_000, 1_000).unwrap().input_cycles(),
            72_000
        );
        assert_eq!(
            Period::for_hz(8_000_000, 3_000).unwrap().input_cycles(),
            2_667
        );
        assert_eq!(
            Period::for_hz(72_000_000, 72_000_000)
                .unwrap()
                .input_cycles(),
            1
        );
        assert_eq!(
            Period::for_hz(72_000_000, 1).unwrap().input_cycles(),
            72_000_000
        );
        assert_eq!(
            Period {
                prescaler: u16::MAX,
                reload: u16::MAX
            }
            .input_cycles(),
            1 << 32
        );
        assert_eq!(Period::for_hz(8_000_000, 0), None);
        assert_eq!(Period::for_hz(8_000_000, 8_000_001), None);
    }

    #[test]
    fn handles_pwm_duty_boundaries() {
        for (input, expected) in [
            (0, Duty::Inactive),
            (100, Duty::Compare(10)),
            (2_500, Duty::Compare(250)),
            (5_000, Duty::Compare(500)),
            (7_500, Duty::Compare(750)),
            (9_900, Duty::Compare(990)),
            (10_000, Duty::Active),
        ] {
            assert_eq!(Duty::from_basis_points(999, input), Some(expected));
        }
        assert_eq!(
            Duty::from_basis_points(u16::MAX, 10_000),
            Some(Duty::Active)
        );
        assert_eq!(Duty::from_basis_points(u16::MAX, 10_001), None);
    }
}
