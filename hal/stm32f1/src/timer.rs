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
