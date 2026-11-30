// SPDX-License-Identifier: Apache-2.0
//! DS0 pin readback validation on the documented TIM3_CH2 route.

use super::runtime;
use anova_board::{
    Led,
    devices::PwmLed,
    rcc::Clocks,
    timer::{Duty, Period, Tim3, timer_clock},
    usart::Usart1,
};
use anova_cortex_m::cycles::CycleCounter;
use core::fmt::Write;

pub(super) fn validate(_led: &Led, uart: &mut Option<Usart1>, clocks: Clocks) {
    let clock = timer_clock(clocks.hclk_hz, clocks.pclk1_hz).unwrap();
    let period = Period::for_hz(clock, 1_000).unwrap();
    // SAFETY: This early probe owns TIM3. The normal Led owner is borrowed
    // and dormant until PB5 is restored. The board example documents this route.
    let mut timer = unsafe { Tim3::claim() };
    unsafe { timer.start_pwm(period, Duty::Inactive, false) };
    // SAFETY: TIM3_CH2 is inactive high and full SWJ remains enabled.
    let pin = unsafe { PwmLed::init() };
    let counter = CycleCounter::probe().unwrap();
    let mut waveforms_ok = true;
    for duty in [0u16, 2_500, 5_000, 10_000] {
        let setting = Duty::from_basis_points(period.reload, duty).unwrap();
        // SAFETY: DS0 permits this active-low PWM, and the probe owns the route.
        unsafe { timer.start_pwm(period, setting, false) };
        runtime::sleep_ticks(2).unwrap();
        let (pass, cycles, low_cycles) =
            measure(|| pin.high(), &counter, clocks.hclk_hz, duty, 1_000);
        waveforms_ok &= pass;
        if let Some(console) = uart.as_mut() {
            let status = if pass { "PASS" } else { "FAIL" };
            let _ = writeln!(
                console,
                "[M9][PWM] {status} PB5 DUTY_BP={duty} PERIOD_CYCLES={cycles} LOW_CYCLES={low_cycles} HCLK={} SOURCE=GPIO_IDR_DWT\r",
                clocks.hclk_hz
            );
        }
        runtime::sleep_ticks(250).unwrap();
    }
    if cfg!(feature = "m9-acceptance") && waveforms_ok {
        for _ in 0..1_000 {
            // SAFETY: The probe still exclusively owns the configured PB5 route.
            unsafe { timer.start_pwm(period, Duty::Active, false) };
            runtime::sleep_ticks(1).unwrap();
            waveforms_ok &= !pin.high();
            timer.stop_pwm();
            runtime::sleep_ticks(1).unwrap();
            waveforms_ok &= pin.high();
            if !waveforms_ok {
                break;
            }
        }
    }
    timer.stop_pwm();
    // Allow the APB timer output and GPIO input synchronizer to settle.
    runtime::sleep_ticks(1).unwrap();
    let stopped = pin.high();
    pin.restore();
    if cfg!(feature = "m9-acceptance") {
        assert!(
            waveforms_ok && stopped,
            "PWM waveform, stress or stop failed"
        );
        if let Some(console) = uart.as_mut() {
            let _ = writeln!(console, "[M9][PWM] PASS START_STOP_ROUNDS=1000\r");
        }
    }
    if let Some(console) = uart.as_mut() {
        let status = if stopped { "PASS" } else { "FAIL" };
        let _ = writeln!(console, "[M9][PWM] {status} PB5 STOPPED_HIGH={stopped}\r");
    }
}

pub(super) fn measure(
    level: impl Fn() -> bool,
    counter: &CycleCounter,
    hclk: u32,
    duty: u16,
    frequency: u32,
) -> (bool, u32, u32) {
    const PERIODS: u32 = 16;
    let began = counter.read();
    let timeout = hclk / 10;
    let mut previous = level();
    let mut falling = None;
    let mut periods = 0;
    let mut lows = 0;
    let mut period_sum = 0u64;
    let mut low_sum = 0u64;
    let mut constant_ok = true;
    for _ in 0..1_000_000 {
        let high = level();
        let now = counter.read();
        if duty == 0 || duty == 10_000 {
            constant_ok &= high == (duty == 0);
            if now.wrapping_sub(began) >= hclk / 100 {
                return (constant_ok, 0, 0);
            }
        } else if high != previous {
            if high {
                if let Some(start) = falling {
                    low_sum += u64::from(now.wrapping_sub(start));
                    lows += 1;
                }
            } else {
                if let Some(start) = falling {
                    period_sum += u64::from(now.wrapping_sub(start));
                    periods += 1;
                }
                falling = Some(now);
            }
            previous = high;
            if periods == PERIODS && lows >= PERIODS {
                let cycles = (period_sum / u64::from(periods)) as u32;
                let low = (low_sum / u64::from(lows)) as u32;
                let expected = hclk / frequency;
                let expected_low = expected * u32::from(duty) / 10_000;
                // Bounds cover polling quantization and interrupt interference.
                let tolerance = expected / 12 + 128;
                return (
                    cycles.abs_diff(expected) <= tolerance
                        && low.abs_diff(expected_low) <= tolerance,
                    cycles,
                    low,
                );
            }
        }
        if now.wrapping_sub(began) >= timeout {
            break;
        }
    }
    (false, 0, 0)
}

#[cfg(not(feature = "m9-acceptance"))]
pub(super) fn finish(mut led: Led, mut uart: Option<Usart1>) -> ! {
    for _ in 0..2 {
        runtime::sleep_ticks(500).unwrap();
        super::validate_active_buzzer(&mut uart);
    }
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(
            console,
            "[M9][OUTPUT] COMPLETE AUDIBLE_CONFIRMATION_PENDING\r"
        );
    }
    loop {
        led.set(true);
        runtime::sleep_ticks(500).unwrap();
        led.set(false);
        runtime::sleep_ticks(500).unwrap();
    }
}
