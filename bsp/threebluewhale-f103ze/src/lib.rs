// SPDX-License-Identifier: Apache-2.0
#![no_std]

#[cfg(target_os = "none")]
use anova_stm32f1::gpio::{Output, Port};

#[cfg(target_os = "none")]
pub use anova_stm32f1::{dma, exti, irq, rcc, timer, usart};

pub const NAME: &str = "Three Blue Whales Elite ME V6";
pub const MCU: &str = "STM32F103ZET6 / Cortex-M3";
pub const FLASH_KIB: u32 = 512;
pub const SRAM_KIB: u32 = 64;
pub const CONSOLE_BAUD: u32 = 115_200;

#[cfg(target_os = "none")]
pub fn init_clock(
    rcc: &mut rcc::Rcc,
    fault: rcc::Fault,
) -> Result<rcc::ClockInit, rcc::ClockError> {
    let crystal = if cfg!(feature = "confirmed-hse-8mhz") {
        rcc::ExternalClock::Crystal8Mhz
    } else {
        rcc::ExternalClock::Unconfirmed
    };
    rcc.configure(crystal, fault)
}

#[cfg(target_os = "none")]
/// # Safety
/// Call once after clock setup with exclusive ownership of USART1 and PA9/PA10.
/// Keep the clock configuration and pin assignment fixed afterwards.
pub unsafe fn init_console(
    rcc: &mut rcc::Rcc,
    clocks: rcc::Clocks,
) -> Result<Option<usart::Usart1>, usart::Error> {
    if cfg!(feature = "confirmed-usart1") {
        // SAFETY: This feature is the operator's confirmation of the board
        // routing and that PA9 can be driven. The startup path owns USART1
        // and both pins, and the BSP keeps clocks unchanged after startup.
        unsafe { usart::Usart1::init(rcc, clocks, CONSOLE_BAUD) }.map(Some)
    } else {
        Ok(None)
    }
}

#[cfg(target_os = "none")]
const DS0_ACTIVE_HIGH: bool = false;

/// The Elite ME V6 DS0 LED on PB5.
#[cfg(target_os = "none")]
pub struct Led(Output);

/// Raw levels in WKUP, KEY0, KEY1 order on the Elite ME V6.
#[cfg(all(target_os = "none", feature = "m9-button-probe"))]
pub struct ButtonInputs([anova_stm32f1::gpio::Gpio; 3]);

#[cfg(all(target_os = "none", feature = "m9-button-probe"))]
impl ButtonInputs {
    /// # Safety
    /// Own PA0, PE4 and PE3, their EXTI mappings and their NVIC vectors.
    /// Keep the GPIO port clocks enabled. Routes are returned masked.
    pub unsafe fn init() -> (Self, [exti::Exti; 3]) {
        use anova_stm32f1::gpio::{Gpio, Mode, Pin};

        let pins = [(Port::A, 0), (Port::E, 4), (Port::E, 3)]
            .map(|(port, number)| Pin::new(port, number).unwrap());
        let modes = [Mode::PullDown, Mode::PullUp, Mode::PullUp];
        let inputs = core::array::from_fn(|i| {
            // SAFETY: The caller owns these pins. The board probe verified
            // the idle levels and polarity with the selected weak pulls.
            unsafe { Gpio::configure(pins[i], modes[i]) }
        });
        // SAFETY: The caller owns the EXTI lines and the GPIO inputs are configured.
        let routes = pins.map(|pin| unsafe { exti::Exti::configure(pin, exti::Edge::Both) });
        (Self(inputs), routes)
    }

    pub fn levels(&self) -> [bool; 3] {
        core::array::from_fn(|index| self.0[index].input_high())
    }
}

#[cfg(target_os = "none")]
impl Led {
    /// Configure DS0 in its inactive state.
    ///
    /// # Safety
    ///
    /// Call once on the Elite ME V6 after reset, with exclusive ownership of
    /// PB5 and no concurrent RCC or GPIOB configuration.
    pub unsafe fn init() -> Self {
        // SAFETY: The board binding is PB5, and the caller owns its configuration.
        Self(unsafe { Output::new(Port::B, 5, !DS0_ACTIVE_HIGH) })
    }

    #[cfg(feature = "device-model")]
    fn release(mut self) {
        self.set(false);
        // SAFETY: M8 is the sole GPIOB configuration writer after boot.
        unsafe { self.0.release() };
    }

    pub fn set(&mut self, on: bool) {
        self.0.set_high(on == DS0_ACTIVE_HIGH);
    }
}

#[cfg(target_os = "none")]
pub mod memory;

#[cfg(all(target_os = "none", feature = "confirmed-m11-touch-probe"))]
pub mod touch_probe;

#[cfg(all(target_os = "none", feature = "device-model"))]
pub mod devices;

#[cfg(all(target_os = "none", feature = "m11-lcd-probe"))]
pub mod lcd_probe;

#[cfg(all(
    target_os = "none",
    any(feature = "m10-probe", feature = "m10-shared-bus")
))]
pub mod buses;

#[cfg(all(target_os = "none", feature = "m10-i2c-pull-probe"))]
/// Counts high samples on PB6 and PB7 in floating, weak pull-up, and restored
/// floating input modes. Each phase samples each line 16 times.
///
/// # Safety
/// The caller owns PB6 and PB7 and keeps both lines in input mode.
pub unsafe fn i2c_pull_probe(mut settle: impl FnMut()) -> [[u8; 2]; 3] {
    use anova_stm32f1::gpio::{Gpio, Mode, Pin};

    let pins = [6, 7].map(|number| Pin::new(Port::B, number).unwrap());
    [Mode::Floating, Mode::PullUp, Mode::Floating].map(|mode| {
        // SAFETY: Both pins are owned and every selected mode is an input.
        let inputs = pins.map(|pin| unsafe { Gpio::configure(pin, mode) });
        let mut high = [0; 2];
        for _ in 0..16 {
            settle();
            for (count, input) in high.iter_mut().zip(&inputs) {
                *count += u8::from(input.input_high());
            }
        }
        high
    })
}
