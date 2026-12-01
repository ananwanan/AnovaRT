// SPDX-License-Identifier: Apache-2.0
//! STM32F103 high-density DMA channel layout and transfer programming.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Channel {
    controller: u8,
    number: u8,
}

impl Channel {
    pub const fn new(controller: u8, number: u8) -> Option<Self> {
        match (controller, number) {
            (1, 1..=7) | (2, 1..=5) => Some(Self { controller, number }),
            _ => None,
        }
    }

    pub const fn resource_id(self) -> u16 {
        (self.controller as u16) << 8 | self.number as u16
    }

    pub const fn irq(self) -> u8 {
        if self.controller == 1 {
            10 + self.number
        } else {
            match self.number {
                1..=3 => 55 + self.number,
                _ => 59,
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Spi1Rx,
    Spi1Tx,
    Spi2Rx,
    Spi2Tx,
    Spi3Rx,
    Spi3Tx,
    I2c1Rx,
    I2c1Tx,
    I2c2Rx,
    I2c2Tx,
}

impl Request {
    pub const fn channel(self) -> Channel {
        let (controller, number) = match self {
            Self::Spi1Rx => (1, 2),
            Self::Spi1Tx => (1, 3),
            Self::Spi2Rx => (1, 4),
            Self::Spi2Tx => (1, 5),
            Self::Spi3Rx => (2, 1),
            Self::Spi3Tx => (2, 2),
            Self::I2c1Rx => (1, 7),
            Self::I2c1Tx => (1, 6),
            Self::I2c2Rx => (1, 5),
            Self::I2c2Tx => (1, 4),
        };
        Channel { controller, number }
    }

    pub const fn register(self) -> u32 {
        match self {
            Self::Spi1Rx | Self::Spi1Tx => 0x4001_300c,
            Self::Spi2Rx | Self::Spi2Tx => 0x4000_380c,
            Self::Spi3Rx | Self::Spi3Tx => 0x4000_3c0c,
            Self::I2c1Rx | Self::I2c1Tx => 0x4000_5410,
            Self::I2c2Rx | Self::I2c2Tx => 0x4000_5810,
        }
    }

    const fn transmits(self) -> bool {
        matches!(
            self,
            Self::Spi1Tx | Self::Spi2Tx | Self::Spi3Tx | Self::I2c1Tx | Self::I2c2Tx
        )
    }

    const fn max_width(self) -> Width {
        match self {
            Self::I2c1Rx | Self::I2c1Tx | Self::I2c2Rx | Self::I2c2Tx => Width::Byte,
            _ => Width::Halfword,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Width {
    Byte,
    Halfword,
    Word,
}

#[derive(Clone, Copy)]
pub enum Priority {
    Low,
    Medium,
    High,
    VeryHigh,
}

#[derive(Clone, Copy)]
pub enum Direction {
    Copy,
    Peripheral(Request),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Count,
    Address,
    Configuration,
    Active,
    Timeout,
    Cancelled,
    Transfer,
}

pub const COMPLETE: u32 = 1 << 1;
pub const TRANSFER_ERROR: u32 = 1 << 3;

/// The interrupt policy runs after the peripheral enables its DMA requests.
/// It must return only after masking its NVIC routes, including on error.
/// The controller driver always disables requests and stops the channels.
#[cfg(target_os = "none")]
pub struct Completion<'a> {
    pub poll: crate::poll::Budget<'a>,
    pub irq: Option<&'a mut dyn FnMut() -> Result<(), Error>>,
}

#[cfg(target_os = "none")]
impl<'a> Completion<'a> {
    pub fn polling(steps: &'a mut u32) -> Self {
        Self {
            poll: crate::poll::Budget::iterations(steps),
            irq: None,
        }
    }
}

pub struct Config {
    pub direction: Direction,
    pub width: Width,
    pub memory_increment: bool,
    pub peripheral_increment: bool,
    pub circular: bool,
    pub priority: Priority,
    /// Enables completion and error interrupts. The caller must install a handler first.
    pub interrupts: bool,
    pub half_interrupt: bool,
}

impl Config {
    /// Validates the transfer and returns CCR without EN and the frame count.
    pub fn registers(
        &self,
        channel: Channel,
        count: usize,
        memory: u32,
        peripheral: u32,
    ) -> Result<(u32, u16), Error> {
        let count = u16::try_from(count)
            .ok()
            .filter(|n| *n != 0)
            .ok_or(Error::Count)?;
        let bytes = 1 << self.width as u32;
        if (memory | peripheral) & (bytes - 1) != 0 {
            return Err(Error::Address);
        }
        let extent = |increment| {
            if increment {
                u32::from(count) * bytes
            } else {
                bytes
            }
        };
        let in_sram = |base: u32, length| {
            base >= 0x2000_0000
                && base
                    .checked_add(length)
                    .is_some_and(|end| end <= 0x2001_0000)
        };
        if !in_sram(memory, extent(self.memory_increment)) {
            return Err(Error::Address);
        }
        let flags = match self.direction {
            Direction::Copy => {
                if self.circular {
                    return Err(Error::Configuration);
                }
                if !in_sram(peripheral, extent(self.peripheral_increment)) {
                    return Err(Error::Address);
                }
                1 << 14
            }
            Direction::Peripheral(request) => {
                if channel != request.channel()
                    || self.peripheral_increment
                    || self.width as u8 > request.max_width() as u8
                {
                    return Err(Error::Configuration);
                }
                if peripheral != request.register() {
                    return Err(Error::Address);
                }
                u32::from(request.transmits()) << 4
            }
        };
        let irq = if self.interrupts { 0xa } else { 0 };
        // SPI and I2C registers use halfword access. DMA converts between
        // the peripheral data register and the selected memory width.
        let peripheral_width = match self.direction {
            Direction::Copy => self.width,
            Direction::Peripheral(_) => Width::Halfword,
        };
        let ccr = flags
            | irq
            | (u32::from(self.half_interrupt) << 2)
            | (u32::from(self.circular) << 5)
            | (u32::from(self.peripheral_increment) << 6)
            | (u32::from(self.memory_increment) << 7)
            | ((peripheral_width as u32) << 8)
            | ((self.width as u32) << 10)
            | ((self.priority as u32) << 12);
        Ok((ccr, count))
    }
}

#[cfg(target_os = "none")]
mod hardware {
    use super::*;
    use crate::mmio;
    use anova_cortex_m::interrupt::{dmb, dsb};

    pub struct DmaChannel(Channel);

    impl DmaChannel {
        /// Reads and acknowledges this channel's individual event flags.
        ///
        /// # Safety
        /// The IRQ handler is authorized by the current channel owner. All
        /// thread-side operations that write the channel must exclude this IRQ.
        pub unsafe fn take_irq(channel: Channel) -> u32 {
            let mut registers = Self(channel);
            let events = registers.events();
            registers.acknowledge(events);
            events
        }

        pub fn channel(&self) -> Channel {
            self.0
        }

        /// # Safety
        /// The caller holds exclusive ownership of this channel, has enabled its
        /// controller clock, and guarantees that the channel is quiescent.
        pub unsafe fn from_claim(channel: Channel) -> Self {
            Self(channel)
        }

        /// Waits for the terminal event without consuming interrupt state for
        /// any other channel. Always stops before returning success.
        pub fn finish_polling(&mut self, budget: &mut u32) -> Result<(), Error> {
            let result = loop {
                let events = self.events();
                if events & 8 != 0 {
                    break Err(Error::Transfer);
                }
                if events & 2 != 0 {
                    break Ok(());
                }
                if *budget == 0 {
                    break Err(Error::Timeout);
                }
                *budget -= 1;
            };
            self.stop()?;
            result
        }

        /// # Safety
        /// The caller must keep all addressed bytes allocated, with stable
        /// addresses and compatible CPU access, until stop returns. This
        /// applies even after task exit and if this handle is forgotten.
        /// The caller owns the request source and serializes all IRQ access.
        pub unsafe fn start(
            &mut self,
            config: &Config,
            count: usize,
            memory: u32,
            peripheral: u32,
        ) -> Result<(), Error> {
            let (ccr, count) = config.registers(self.0, count, memory, peripheral)?;
            if self.active() {
                return Err(Error::Active);
            }
            self.acknowledge(0xe);
            // SAFETY: The channel is disabled and addresses and fields are validated.
            unsafe {
                let base = self.registers();
                mmio::write(base + 4, count.into());
                mmio::write(base + 8, peripheral);
                mmio::write(base + 12, memory);
                dmb();
                mmio::write(base, ccr | 1);
            }
            Ok(())
        }

        pub fn active(&self) -> bool {
            // SAFETY: The channel token identifies the aligned CCR.
            unsafe { mmio::read(self.registers()) & 1 != 0 }
        }

        /// Returns channel-local TCIF, HTIF and TEIF bits at positions 1, 2 and 3.
        pub fn events(&self) -> u32 {
            // SAFETY: The channel identifies the controller ISR.
            unsafe { (mmio::read(self.base()) >> self.shift()) & 0xe }
        }

        pub fn remaining(&self) -> u16 {
            // SAFETY: CNDTR is readable during a transfer and fits in 16 bits.
            unsafe { mmio::read(self.registers() + 4) as u16 }
        }

        pub fn acknowledge(&mut self, events: u32) {
            // SAFETY: IFCR clears only the selected channel's indicated flags.
            unsafe { mmio::write(self.base() + 4, (events & 0xe) << self.shift()) }
        }

        pub fn stop(&mut self) -> Result<(), Error> {
            // SAFETY: The channel token grants exclusive control of CCR.
            unsafe { mmio::write(self.registers(), 0) };
            dsb();
            if self.active() {
                return Err(Error::Active);
            }
            self.acknowledge(0xe);
            dmb();
            Ok(())
        }

        fn base(&self) -> usize {
            if self.0.controller == 1 {
                0x4002_0000
            } else {
                0x4002_0400
            }
        }

        fn registers(&self) -> usize {
            self.base() + 8 + (usize::from(self.0.number) - 1) * 20
        }

        fn shift(&self) -> u32 {
            4 * (u32::from(self.0.number) - 1)
        }
    }
}

#[cfg(target_os = "none")]
pub use hardware::DmaChannel;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mappings_and_shared_irq() {
        assert_eq!(Request::Spi2Rx.channel(), Request::I2c2Tx.channel());
        assert_eq!(Request::Spi2Tx.channel(), Request::I2c2Rx.channel());
        assert_eq!(
            Channel::new(2, 4).unwrap().irq(),
            Channel::new(2, 5).unwrap().irq()
        );
        assert_eq!(Channel::new(2, 6), None);
        assert_eq!(Request::Spi1Rx.channel().irq(), 12);
    }

    #[test]
    fn peripheral_requests_use_halfword_dr_and_validate_channel() {
        let request = Request::I2c1Tx;
        let mut config = Config {
            direction: Direction::Peripheral(request),
            width: Width::Byte,
            memory_increment: true,
            peripheral_increment: false,
            circular: false,
            priority: Priority::High,
            interrupts: false,
            half_interrupt: false,
        };
        assert_eq!(
            config.registers(request.channel(), 1, 0x2000_0001, request.register()),
            Ok((0x2190, 1))
        );
        assert_eq!(
            config.registers(
                Request::I2c1Rx.channel(),
                1,
                0x2000_0001,
                request.register()
            ),
            Err(Error::Configuration)
        );
        config.width = Width::Halfword;
        assert_eq!(
            config.registers(request.channel(), 1, 0x2000_0000, request.register()),
            Err(Error::Configuration)
        );
    }

    #[test]
    fn checks_counts_alignment_and_ranges() {
        let channel = Channel::new(1, 1).unwrap();
        let config = Config {
            direction: Direction::Copy,
            width: Width::Word,
            memory_increment: true,
            peripheral_increment: true,
            circular: false,
            priority: Priority::High,
            interrupts: true,
            half_interrupt: true,
        };
        assert_eq!(
            config.registers(channel, 4, 0x2000_0000, 0x2000_0010),
            Ok((0x6ace, 4))
        );
        assert_eq!(
            config.registers(channel, 0, 0x2000_0000, 0x2000_0010),
            Err(Error::Count)
        );
        assert_eq!(
            config.registers(channel, 65536, 0x2000_0000, 0x2000_0010),
            Err(Error::Count)
        );
        assert_eq!(
            config.registers(channel, 4, 0x2000_0001, 0x2000_0010),
            Err(Error::Address)
        );
        assert_eq!(
            config.registers(channel, 2, 0x2000_fffc, 0x2000_0010),
            Err(Error::Address)
        );
    }
}
