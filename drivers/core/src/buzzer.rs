// SPDX-License-Identifier: Apache-2.0
//! Active GPIO and passive PWM buzzer control.

use crate::{DeviceError, OutputPin, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tone {
    pub frequency_hz: u32,
    pub duty_basis_points: u16,
}

/// PWM backends must preserve channel ownership and drive the inactive level on stop.
pub trait ToneOutput {
    fn start(&mut self, tone: Tone, active_high: bool) -> Result<()>;
    fn stop(&mut self, active_high: bool) -> Result<()>;
}

pub enum Output<'a> {
    Active(&'a mut dyn OutputPin),
    Passive(&'a mut dyn ToneOutput),
}

pub struct Buzzer<'a> {
    output: Output<'a>,
    active_high: bool,
    active: bool,
    timing: Option<(u32, u32)>,
}

impl<'a> Buzzer<'a> {
    pub fn new(output: Output<'a>, active_high: bool) -> Result<Self> {
        let mut buzzer = Self {
            output,
            active_high,
            active: false,
            timing: None,
        };
        buzzer.stop()?;
        Ok(buzzer)
    }

    pub fn start(&mut self, tone: Option<Tone>) -> Result<()> {
        let result = match (&mut self.output, tone) {
            (Output::Active(pin), None) => set_pin(*pin, self.active_high),
            (Output::Passive(pwm), Some(tone))
                if tone.frequency_hz != 0 && (1..10_000).contains(&tone.duty_basis_points) =>
            {
                pwm.start(tone, self.active_high)
            }
            _ => return Err(DeviceError::InvalidArgument),
        };
        if let Err(error) = result {
            self.stop()?;
            return Err(error);
        }
        self.active = true;
        self.timing = None;
        Ok(())
    }

    /// The caller arranges a wakeup with its timer service and calls service.
    /// A subsequent start or stop supersedes the previous deadline.
    pub fn start_for(&mut self, tone: Option<Tone>, now: u32, ticks: u32) -> Result<()> {
        if !(1..=i32::MAX as u32).contains(&ticks) {
            return Err(DeviceError::InvalidArgument);
        }
        self.start(tone)?;
        self.timing = Some((now, ticks));
        Ok(())
    }

    pub fn service(&mut self, now: u32) -> Result<()> {
        if let Some((start, duration)) = self.timing
            && now.wrapping_sub(start) >= duration
        {
            self.stop()?;
        }
        Ok(())
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn stop(&mut self) -> Result<()> {
        match &mut self.output {
            Output::Active(pin) => set_pin(*pin, !self.active_high)?,
            Output::Passive(pwm) => pwm.stop(self.active_high)?,
        }
        self.active = false;
        self.timing = None;
        Ok(())
    }
}

impl Drop for Buzzer<'_> {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

fn set_pin(pin: &mut dyn OutputPin, high: bool) -> Result<()> {
    if high { pin.set_high() } else { pin.set_low() }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pin(bool);
    impl OutputPin for Pin {
        fn set_low(&mut self) -> Result<()> {
            self.0 = false;
            Ok(())
        }
        fn set_high(&mut self) -> Result<()> {
            self.0 = true;
            Ok(())
        }
    }

    #[test]
    fn active_low_timing_wrap_restart_and_drop() {
        let mut pin = Pin(false);
        {
            let mut buzzer = Buzzer::new(Output::Active(&mut pin), false).unwrap();
            buzzer.start_for(None, u32::MAX - 2, 5).unwrap();
            buzzer.service(1).unwrap();
            assert!(buzzer.is_active());
            buzzer.service(2).unwrap();
            assert!(!buzzer.is_active());
            buzzer.stop().unwrap();
            buzzer.start_for(None, 10, 3).unwrap();
            buzzer.start(None).unwrap();
            buzzer.service(20).unwrap();
            assert!(buzzer.is_active());
        }
        assert!(pin.0);
    }

    struct Pwm(Option<Tone>);
    impl ToneOutput for Pwm {
        fn start(&mut self, tone: Tone, high: bool) -> Result<()> {
            assert!(high);
            self.0 = Some(tone);
            if tone.frequency_hz == 1 {
                return Err(DeviceError::Io);
            }
            Ok(())
        }
        fn stop(&mut self, _: bool) -> Result<()> {
            self.0 = None;
            Ok(())
        }
    }

    #[test]
    fn passive_start_and_rollback() {
        let mut pwm = Pwm(None);
        let mut buzzer = Buzzer::new(Output::Passive(&mut pwm), true).unwrap();
        let tone = Tone {
            frequency_hz: 2000,
            duty_basis_points: 5000,
        };
        buzzer.start(Some(tone)).unwrap();
        assert!(buzzer.is_active());
        assert_eq!(
            buzzer.start(Some(Tone {
                frequency_hz: 1,
                ..tone
            })),
            Err(DeviceError::Io)
        );
        assert!(!buzzer.is_active());
        drop(buzzer);
        assert_eq!(pwm.0, None);
    }
}
