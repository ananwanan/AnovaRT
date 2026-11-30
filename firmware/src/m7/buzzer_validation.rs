// SPDX-License-Identifier: Apache-2.0
//! Operator-triggered PB8 drive and acoustic diagnosis on the V6 board.

use super::{output_validation, runtime};
use anova_board::{
    ButtonInputs, Led,
    devices::{ActiveBuzzer, BuzzerPwm},
    rcc::Clocks,
    timer::{Duty, Period, Tim4Ch3, timer_clock},
    usart::Usart1,
};
use anova_cortex_m::cycles::CycleCounter;
use anova_device::{
    OutputPin,
    button::{Button, ButtonEvent},
};
use core::fmt::Write;

pub(super) fn run(mut led: Led, mut uart: Option<Usart1>, clocks: Clocks) -> ! {
    // SAFETY: The software EXTI check has released these routes. This exclusive
    // diagnostic owns the inputs and leaves all three physical EXTI routes masked.
    let (inputs, _routes) = unsafe { ButtonInputs::init() };
    let mut wake = Button::new(true, 20, inputs.levels()[0], crate::m2::ticks()).unwrap();
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(
            console,
            "[M9][BUZZER][DIAG] READY PRESS_WKUP DC_2S SILENCE_2S PWM_2KHZ_2S\r"
        );
    }
    loop {
        runtime::sleep_ticks(10).unwrap();
        wake.observe(inputs.levels()[0], crate::m2::ticks(), false);
        if wake.take_event() == Some(ButtonEvent::Pressed) {
            led.set(true);
            diagnose(&mut uart, clocks);
            led.set(false);
        }
    }
}

fn diagnose(uart: &mut Option<Usart1>, clocks: Clocks) {
    {
        // SAFETY: V6 Q3/R106/R312 document PB8 active-high, inactive-low drive.
        let mut pin = unsafe { ActiveBuzzer::init(false) };
        pin.set_high().unwrap();
        runtime::sleep_ticks(1).unwrap();
        if let Some(console) = uart.as_mut() {
            let _ = writeln!(
                console,
                "[M9][BUZZER][DIAG] DC_ON PB8_HIGH={}\r",
                pin.high()
            );
        }
        runtime::sleep_ticks(2_000).unwrap();
        pin.set_low().unwrap();
        runtime::sleep_ticks(1).unwrap();
        if let Some(console) = uart.as_mut() {
            let _ = writeln!(
                console,
                "[M9][BUZZER][DIAG] DC_OFF PB8_HIGH={}\r",
                pin.high()
            );
        }
        runtime::sleep_ticks(2_000).unwrap();
    }
    let period =
        Period::for_hz(timer_clock(clocks.hclk_hz, clocks.pclk1_hz).unwrap(), 2_000).unwrap();
    let duty = Duty::from_basis_points(period.reload, 5_000).unwrap();
    // SAFETY: The TIM4 probe has finished. This diagnostic exclusively owns
    // TIM4 and the verified PB8/Q3 route, with its default mapping.
    let mut timer = unsafe { Tim4Ch3::claim() };
    unsafe { timer.start_pwm(period, Duty::Inactive, true) };
    let pin = unsafe { BuzzerPwm::init() };
    unsafe { timer.start_pwm(period, duty, true) };
    let counter = CycleCounter::probe().unwrap();
    let (pass, period_cycles, low_cycles) =
        output_validation::measure(|| pin.high(), &counter, clocks.hclk_hz, 5_000, 2_000);
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(
            console,
            "[M9][BUZZER][DIAG] PWM_ON PIN_WAVEFORM={pass} PERIOD_CYCLES={period_cycles} LOW_CYCLES={low_cycles}\r"
        );
    }
    runtime::sleep_ticks(2_000).unwrap();
    timer.stop_pwm();
    runtime::sleep_ticks(1).unwrap();
    if let Some(console) = uart.as_mut() {
        let _ = writeln!(
            console,
            "[M9][BUZZER][DIAG] PWM_OFF PB8_HIGH={} COMPLETE\r",
            pin.high()
        );
    }
    pin.park_low();
}
