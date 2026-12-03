// SPDX-License-Identifier: Apache-2.0

#[cfg(target_os = "none")]
use crate::mmio;

#[cfg(target_os = "none")]
const RCC_APB2ENR: usize = 0x4002_1018;

/// GPIO banks present on STM32F103ZET6.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Port {
    A,
    B,
    C,
    D,
    E,
    F,
    G,
}

impl Port {
    pub const fn index(self) -> u8 {
        self as u8
    }

    #[cfg(target_os = "none")]
    fn registers(self) -> (usize, u32) {
        (
            0x4001_0800 + usize::from(self.index()) * 0x400,
            1 << (self.index() + 2),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pin {
    port: Port,
    number: u8,
}

impl Pin {
    pub const fn new(port: Port, number: u8) -> Option<Self> {
        if number < 16 {
            Some(Self { port, number })
        } else {
            None
        }
    }

    pub const fn port(self) -> Port {
        self.port
    }
    pub const fn number(self) -> u8 {
        self.number
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Speed {
    Mhz2 = 2,
    Mhz10 = 1,
    Mhz50 = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Analog,
    Floating,
    PullUp,
    PullDown,
    PushPull(Speed, bool),
    OpenDrain(Speed, bool),
    AlternatePushPull(Speed, bool),
    AlternateOpenDrain(Speed, bool),
}

impl Mode {
    // The optional latch value is written before switching the configuration.
    const fn configuration(self) -> (u32, Option<bool>) {
        match self {
            Self::Analog => (0, None),
            Self::Floating => (4, None),
            Self::PullUp => (8, Some(true)),
            Self::PullDown => (8, Some(false)),
            Self::PushPull(speed, high) => (speed as u32, Some(high)),
            Self::OpenDrain(speed, high) => (4 | speed as u32, Some(high)),
            Self::AlternatePushPull(speed, high) => (8 | speed as u32, Some(high)),
            Self::AlternateOpenDrain(speed, high) => (12 | speed as u32, Some(high)),
        }
    }
}

const fn config_field(pin: u8) -> (usize, u32) {
    (if pin < 8 { 0 } else { 4 }, (pin as u32 % 8) * 4)
}

const fn bsrr(pin: u8, high: bool) -> u32 {
    1 << (pin as u32 + if high { 0 } else { 16 })
}

/// An exclusively owned and configured GPIO pin.
#[cfg(target_os = "none")]
pub struct Gpio(Pin);

#[cfg(target_os = "none")]
impl Gpio {
    /// # Safety
    /// The caller owns the pin, has verified the selected mode and initial
    /// level on this board, and keeps the shared port clock available. Never
    /// reconfigure the pin or its latch from NMI, HardFault, or DMA.
    pub unsafe fn configure(pin: Pin, mode: Mode) -> Self {
        let (field, initial) = mode.configuration();
        Self::configure_field(pin, field, initial, true)
    }

    fn configure_field(pin: Pin, field: u32, latch: Option<bool>, preload: bool) -> Self {
        let (base, clock) = pin.port.registers();
        let (offset, shift) = config_field(pin.number);
        anova_cortex_m::interrupt::critical_section(|| {
            // SAFETY: The validated pin selects aligned STM32F1 registers.
            // The single-core mask protects RCC/CR RMW against configurable IRQs.
            unsafe {
                mmio::write(RCC_APB2ENR, mmio::read(RCC_APB2ENR) | clock);
                let _ = mmio::read(RCC_APB2ENR);
                if preload && let Some(high) = latch {
                    mmio::write(base + 0x10, bsrr(pin.number, high));
                }
                let address = base + offset;
                mmio::write(
                    address,
                    (mmio::read(address) & !(0xf << shift)) | (field << shift),
                );
                if !preload && let Some(high) = latch {
                    mmio::write(base + 0x10, bsrr(pin.number, high));
                }
            }
        });
        Self(pin)
    }

    pub fn input_high(&self) -> bool {
        self.read_bit(0x08)
    }

    pub fn latch_high(&self) -> bool {
        self.read_bit(0x0c)
    }

    fn read_bit(&self, offset: usize) -> bool {
        // SAFETY: The owned pin's port is clocked and each caller supplies IDR or ODR.
        unsafe { mmio::read(self.0.port.registers().0 + offset) & (1 << self.0.number) != 0 }
    }

    /// Change the owned pin's output latch with a single BSRR write.
    pub fn set_high(&mut self, high: bool) {
        // SAFETY: The pin and port clock remain owned throughout this access.
        unsafe { mmio::write(self.0.port.registers().0 + 0x10, bsrr(self.0.number, high)) }
    }

    /// Serialize the latch read and BSRR write against tasks and configurable IRQs.
    pub fn toggle(&mut self) {
        anova_cortex_m::interrupt::critical_section(|| self.set_high(!self.latch_high()));
    }

    /// Restore a board-approved idle configuration before releasing the claim.
    ///
    /// # Safety
    /// The caller must confirm that the supplied idle mode is safe on the PCB.
    pub unsafe fn release(self, idle: Mode) {
        // SAFETY: Ownership is retained until return and the caller verifies idle.
        let _ = unsafe { Self::configure(self.0, idle) };
    }
}

/// Saves the GPIO mode and output latch of an exclusive pin. The shared
/// GPIO clock stays enabled under the BSP's clock-gate policy.
#[cfg(target_os = "none")]
pub struct SavedPin {
    pin: Pin,
    field: u32,
    latch: bool,
}

#[cfg(target_os = "none")]
impl SavedPin {
    /// # Safety
    /// Keep exclusive pin and compatible GPIO clock claims for this guard's
    /// lifetime, with no reconfiguration or writes by NMI, HardFault or DMA.
    pub unsafe fn capture(pin: Pin) -> Self {
        let (base, clock) = pin.port.registers();
        let (offset, shift) = config_field(pin.number);
        anova_cortex_m::interrupt::critical_section(|| {
            // SAFETY: The caller owns the validated pin and its clock access.
            unsafe {
                mmio::write(RCC_APB2ENR, mmio::read(RCC_APB2ENR) | clock);
                let _ = mmio::read(RCC_APB2ENR);
                Self {
                    pin,
                    field: (mmio::read(base + offset) >> shift) & 0xf,
                    latch: mmio::read(base + 0x0c) & (1 << pin.number) != 0,
                }
            }
        })
    }

    /// # Safety
    /// The board must permit the given mode and initial level for this pin.
    pub unsafe fn configure(&mut self, mode: Mode) {
        // SAFETY: The guard keeps ownership, and the caller verifies this mode.
        let _ = unsafe { Gpio::configure(self.pin, mode) };
    }

    pub fn input_high(&self) -> bool {
        Gpio(self.pin).input_high()
    }

    /// Change the output latch of the owned pin.
    pub fn set_high(&mut self, high: bool) {
        Gpio(self.pin).set_high(high);
    }
}

#[cfg(target_os = "none")]
impl Drop for SavedPin {
    fn drop(&mut self) {
        // Restore inputs before their saved latch so a low reset latch
        // cannot briefly assert a chip select that we were driving high.
        let preload = self.field & 3 != 0;
        let _ = Gpio::configure_field(self.pin, self.field, Some(self.latch), preload);
    }
}

/// Compatibility wrapper for the existing board LED.
#[cfg(target_os = "none")]
pub struct Output(Gpio);

#[cfg(target_os = "none")]
impl Output {
    /// # Safety
    /// The caller owns this pin and verifies 2 MHz push-pull output on the board.
    pub unsafe fn new(port: Port, pin: u8, initial_high: bool) -> Self {
        // SAFETY: The caller guarantees ownership and validates the board mode.
        Self(unsafe {
            Gpio::configure(
                Pin::new(port, pin).unwrap(),
                Mode::PushPull(Speed::Mhz2, initial_high),
            )
        })
    }

    /// # Safety
    /// The board must permit floating input when the output is released.
    pub unsafe fn release(self) {
        // SAFETY: The caller verifies that the floating reset mode is safe.
        unsafe { self.0.release(Mode::Floating) };
    }

    pub fn set_high(&mut self, high: bool) {
        self.0.set_high(high);
    }

    pub fn input_high(&self) -> bool {
        self.0.input_high()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_pin_boundaries_and_encodes_modes() {
        assert_eq!(Pin::new(Port::G, 15).unwrap().number(), 15);
        assert_eq!(Pin::new(Port::A, 16), None);
        assert_eq!(Port::G.index(), 6);
        assert_eq!(Mode::Analog.configuration(), (0, None));
        assert_eq!(Mode::Floating.configuration(), (4, None));
        assert_eq!(Mode::PullUp.configuration(), (8, Some(true)));
        assert_eq!(Mode::PullDown.configuration(), (8, Some(false)));
        assert_eq!(
            Mode::PushPull(Speed::Mhz2, true).configuration(),
            (2, Some(true))
        );
        assert_eq!(
            Mode::OpenDrain(Speed::Mhz10, false).configuration(),
            (5, Some(false))
        );
        assert_eq!(
            Mode::AlternatePushPull(Speed::Mhz50, false).configuration(),
            (11, Some(false))
        );
        assert_eq!(
            Mode::AlternateOpenDrain(Speed::Mhz2, true).configuration(),
            (14, Some(true))
        );
    }

    #[test]
    fn selects_low_and_high_configuration_words() {
        assert_eq!(config_field(0), (0, 0));
        assert_eq!(config_field(7), (0, 28));
        assert_eq!(config_field(8), (4, 0));
        assert_eq!(config_field(15), (4, 28));
    }

    #[test]
    fn sets_or_resets_only_the_requested_pin() {
        assert_eq!(bsrr(0, true), 0x0000_0001);
        assert_eq!(bsrr(15, true), 0x0000_8000);
        assert_eq!(bsrr(0, false), 0x0001_0000);
        assert_eq!(bsrr(15, false), 0x8000_0000);
    }
}
