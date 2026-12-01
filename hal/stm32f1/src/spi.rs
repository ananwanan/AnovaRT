// SPDX-License-Identifier: Apache-2.0
//! Bounded STM32F1 SPI master polling.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Mode0,
    Mode1,
    Mode2,
    Mode3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidFrequency,
    LengthMismatch,
    Timeout,
    Overrun,
    ModeFault,
    Busy,
    RecoveryFailed,
}

#[derive(Clone, Copy)]
pub struct Config {
    pub mode: Mode,
    pub lsb_first: bool,
    pub max_hz: u32,
}

impl Config {
    /// Returns CR1 without SPE and the resulting clock frequency.
    pub fn registers(self, pclk: u32, wide: bool) -> Result<(u16, u32), Error> {
        if pclk == 0 || self.max_hz == 0 {
            return Err(Error::InvalidFrequency);
        }
        for br in 0..8 {
            let div = 2 << br;
            if pclk.div_ceil(div) <= self.max_hz {
                let cr1 = (1 << 9)
                    | (1 << 8)
                    | (1 << 2)
                    | ((wide as u16) << 11)
                    | ((self.lsb_first as u16) << 7)
                    | (br << 3)
                    | self.mode as u16;
                return Ok((cr1, pclk / div));
            }
        }
        Err(Error::InvalidFrequency)
    }
}

#[cfg(target_os = "none")]
mod hardware {
    use super::*;
    use crate::dma;
    use crate::gpio::Gpio;
    use crate::poll::Budget;

    #[derive(Clone, Copy)]
    pub enum Instance {
        Spi1,
        Spi2,
        Spi3,
    }

    pub struct Spi {
        base: usize,
        pclk: u32,
        cr1: u16,
        wide: bool,
        selected: bool,
    }

    const SPE: u16 = 1 << 6;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum DmaError {
        Spi(Error),
        Channel(dma::Error),
    }

    impl From<Error> for DmaError {
        fn from(error: Error) -> Self {
            Self::Spi(error)
        }
    }

    /// An active-low chip select and its per-device bus configuration.
    pub struct Device {
        select: Gpio,
        config: Config,
        wide: bool,
    }

    impl Device {
        /// # Safety
        /// The output must be inactive and connected to the intended active-low
        /// device. The caller guarantees that all devices on this bus are idle.
        pub unsafe fn new(select: Gpio, config: Config, wide: bool) -> Self {
            Self {
                select,
                config,
                wide,
            }
        }

        /// Holds CS and the bus loan across all phases of a transaction.
        pub fn transaction<T, E: From<Error>>(
            &mut self,
            bus: &mut Spi,
            operation: impl FnOnce(&mut Spi) -> Result<T, E>,
        ) -> Result<T, E> {
            if bus.selected {
                return Err(Error::Busy.into());
            }
            bus.configure(self.config, self.wide)?;
            bus.selected = true;
            self.select.set_high(false);
            let result = operation(bus);
            self.select.set_high(true);
            bus.selected = false;
            result
        }

        pub fn release(self) -> Gpio {
            self.select
        }
    }

    impl Spi {
        /// # Safety
        /// The caller owns the selected peripheral and its pins, supplies the
        /// actual APB frequency, and has enabled its clock and reset the block.
        pub unsafe fn new(
            instance: Instance,
            pclk: u32,
            config: Config,
            wide: bool,
        ) -> Result<(Self, u32), Error> {
            let (cr1, hz) = config.registers(pclk, wide)?;
            let base = match instance {
                Instance::Spi1 => 0x4001_3000,
                Instance::Spi2 => 0x4000_3800,
                Instance::Spi3 => 0x4000_3c00,
            };
            let mut spi = Self {
                base,
                pclk,
                cr1,
                wide,
                selected: false,
            };
            spi.write(0, cr1);
            spi.write(4, 0);
            spi.write(0, cr1 | SPE);
            Ok((spi, hz))
        }

        fn configure(&mut self, config: Config, wide: bool) -> Result<(), Error> {
            let (cr1, _) = config.registers(self.pclk, wide)?;
            if self.cr1 != cr1 {
                self.write(0, self.cr1);
                self.cr1 = cr1;
                self.wide = wide;
                self.write(0, cr1 | SPE);
            }
            Ok(())
        }

        pub fn shutdown(self) {
            let mut spi = self;
            spi.write(0, spi.cr1);
        }

        /// Runs a polled, full-duplex DMA exchange with CS owned by the caller.
        ///
        /// # Safety
        /// The source and destination must satisfy DMA ownership, alignment and
        /// lifetime requirements, including if a stop fails or the task exits.
        /// Both channel tokens must be exclusive to this SPI transaction.
        pub unsafe fn transfer_dma(
            &mut self,
            channels: [&mut dma::DmaChannel; 2],
            addresses: [u32; 2],
            count: usize,
            budget: &mut u32,
        ) -> Result<(), DmaError> {
            // SAFETY: The caller owns both channels and the DMA buffers.
            unsafe {
                self.transfer_dma_with(
                    channels,
                    addresses,
                    count,
                    &mut dma::Completion::polling(budget),
                )
            }
        }

        /// Exchanges full-duplex frames under the supplied completion policy.
        ///
        /// # Safety
        /// The caller owns both mapped channels and both DMA buffers until
        /// confirmed stop. The IRQ policy must serialize flag writes against
        /// setup and teardown and obey the completion contract.
        pub unsafe fn transfer_dma_with(
            &mut self,
            channels: [&mut dma::DmaChannel; 2],
            addresses: [u32; 2],
            count: usize,
            completion: &mut dma::Completion<'_>,
        ) -> Result<(), DmaError> {
            let [rx, tx] = channels;
            let [destination, source] = addresses;
            let (rx_request, tx_request) = match self.base {
                0x4001_3000 => (dma::Request::Spi1Rx, dma::Request::Spi1Tx),
                0x4000_3800 => (dma::Request::Spi2Rx, dma::Request::Spi2Tx),
                _ => (dma::Request::Spi3Rx, dma::Request::Spi3Tx),
            };
            let config = |request| dma::Config {
                direction: dma::Direction::Peripheral(request),
                width: if self.wide {
                    dma::Width::Halfword
                } else {
                    dma::Width::Byte
                },
                memory_increment: true,
                peripheral_increment: false,
                circular: false,
                priority: dma::Priority::High,
                interrupts: completion.irq.is_some(),
                half_interrupt: false,
            };
            let rx_config = config(rx_request);
            let tx_config = config(tx_request);
            rx_config
                .registers(rx.channel(), count, destination, rx_request.register())
                .map_err(DmaError::Channel)?;
            tx_config
                .registers(tx.channel(), count, source, tx_request.register())
                .map_err(DmaError::Channel)?;
            if rx.active() || tx.active() {
                return Err(DmaError::Channel(dma::Error::Active));
            }
            // SAFETY: Validated dedicated RX/TX channels. The caller guarantees
            // both buffers stay accessible to DMA and exclusive for the transfer.
            let result = unsafe {
                rx.start(&rx_config, count, destination, rx_request.register())
                    .and_then(|()| tx.start(&tx_config, count, source, tx_request.register()))
            };
            let result = result.map_err(DmaError::Channel).and_then(|()| {
                self.write(4, 3);
                let finished = if let Some(wait) = completion.irq.as_mut() {
                    wait()
                } else {
                    Self::poll_dma(rx, tx, &mut completion.poll)
                };
                finished.map_err(DmaError::Channel)?;
                self.wait(0x82, 2, &mut completion.poll)
                    .map_err(DmaError::Spi)
            });
            self.write(4, 0);
            let tx_stopped = tx.stop();
            let rx_stopped = rx.stop();
            tx_stopped.and(rx_stopped).map_err(DmaError::Channel)?;
            if result.is_err() {
                self.drain_after_dma_error().map_err(DmaError::Spi)?;
            }
            result
        }

        fn drain_after_dma_error(&mut self) -> Result<(), Error> {
            // With requests off, at most the shift register and TX buffer
            // still hold frames. Keep CS asserted while draining these.
            // RM0008 25.3.8 requires TXE before checking BSY to disable SPI.
            for _ in 0..20_000 {
                let status = self.read(8);
                if status & 1 != 0 {
                    let _ = self.read(12);
                }
                if status & 0x82 == 2 || status & (1 << 5) != 0 {
                    self.recover();
                    return Ok(());
                }
            }
            self.write(0, self.cr1);
            Err(Error::RecoveryFailed)
        }

        fn poll_dma(
            rx: &dma::DmaChannel,
            tx: &dma::DmaChannel,
            budget: &mut Budget<'_>,
        ) -> Result<(), dma::Error> {
            while budget.step() {
                let rx_events = rx.events();
                let tx_events = tx.events();
                if (rx_events | tx_events) & dma::TRANSFER_ERROR != 0 {
                    return Err(dma::Error::Transfer);
                }
                if (rx_events & tx_events) & dma::COMPLETE != 0 {
                    return Ok(());
                }
            }
            Err(dma::Error::Timeout)
        }

        /// Runs a complete full-duplex exchange. Empty TX supplies dummy 0xff.
        /// Empty RX discards returned data. The caller owns CS across phases.
        pub fn transfer8(
            &mut self,
            tx: &[u8],
            rx: &mut [u8],
            budget: &mut u32,
        ) -> Result<(), Error> {
            let len = Self::length(self.wide, tx.len(), rx.len())?;
            self.exchange(len, budget, |bus, i, budget| {
                let data = bus.frame(tx.get(i).copied().unwrap_or(0xff).into(), budget)?;
                if let Some(slot) = rx.get_mut(i) {
                    *slot = data as u8;
                }
                Ok(())
            })
        }

        pub fn transfer16(
            &mut self,
            tx: &[u16],
            rx: &mut [u16],
            budget: &mut u32,
        ) -> Result<(), Error> {
            let len = Self::length(!self.wide, tx.len(), rx.len())?;
            self.exchange(len, budget, |bus, i, budget| {
                let data = bus.frame(tx.get(i).copied().unwrap_or(0xffff), budget)?;
                if let Some(slot) = rx.get_mut(i) {
                    *slot = data;
                }
                Ok(())
            })
        }

        pub fn transfer8_in_place(
            &mut self,
            frames: &mut [u8],
            budget: &mut u32,
        ) -> Result<(), Error> {
            let len = Self::length(self.wide, frames.len(), frames.len())?;
            self.exchange(len, budget, |bus, i, budget| {
                frames[i] = bus.frame(u16::from(frames[i]), budget)? as u8;
                Ok(())
            })
        }

        pub fn transfer16_in_place(
            &mut self,
            frames: &mut [u16],
            budget: &mut u32,
        ) -> Result<(), Error> {
            let len = Self::length(!self.wide, frames.len(), frames.len())?;
            self.exchange(len, budget, |bus, i, budget| {
                frames[i] = bus.frame(frames[i], budget)?;
                Ok(())
            })
        }

        fn length(wrong_width: bool, tx: usize, rx: usize) -> Result<usize, Error> {
            if wrong_width || (tx != 0 && rx != 0 && tx != rx) {
                return Err(Error::LengthMismatch);
            }
            Ok(tx.max(rx))
        }

        fn exchange(
            &mut self,
            len: usize,
            budget: &mut u32,
            mut transfer: impl FnMut(&mut Self, usize, &mut u32) -> Result<(), Error>,
        ) -> Result<(), Error> {
            let result = (|| {
                for i in 0..len {
                    transfer(self, i, budget)?;
                }
                self.wait(0x82, 2, &mut Budget::iterations(budget))
            })();
            if result.is_err() {
                self.recover();
            }
            result
        }

        fn frame(&mut self, value: u16, budget: &mut u32) -> Result<u16, Error> {
            let mut budget = Budget::iterations(budget);
            self.wait(2, 2, &mut budget)?;
            self.write(12, value);
            self.wait(1, 1, &mut budget)?;
            Ok(self.read(12))
        }

        fn recover(&mut self) {
            self.write(0, self.cr1);
            // Reading DR then SR clears OVR. Reading SR then writing CR1 clears MODF.
            let _ = self.read(12);
            let _ = self.read(8);
            self.write(0, self.cr1 | SPE);
        }

        fn wait(&self, mask: u16, expected: u16, budget: &mut Budget<'_>) -> Result<(), Error> {
            while budget.step() {
                let status = self.read(8);
                if status & (1 << 5) != 0 {
                    return Err(Error::ModeFault);
                }
                if status & (1 << 6) != 0 {
                    return Err(Error::Overrun);
                }
                if status & mask == expected {
                    return Ok(());
                }
            }
            Err(Error::Timeout)
        }

        fn read(&self, offset: usize) -> u16 {
            // SAFETY: RM0008 specifies halfword or word access to SPI registers.
            unsafe { core::ptr::read_volatile(core::ptr::without_provenance(self.base + offset)) }
        }

        fn write(&mut self, offset: usize, data: u16) {
            // SAFETY: This instance owns the aligned halfword register.
            unsafe {
                core::ptr::write_volatile(
                    core::ptr::without_provenance_mut(self.base + offset),
                    data,
                )
            }
        }
    }
}

#[cfg(target_os = "none")]
pub use hardware::{Device, DmaError, Instance, Spi};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_width_and_divider() {
        for (bits, mode) in [Mode::Mode0, Mode::Mode1, Mode::Mode2, Mode::Mode3]
            .into_iter()
            .enumerate()
        {
            let cfg = Config {
                mode,
                lsb_first: true,
                max_hz: 10_000_000,
            };
            let (cr1, hz) = cfg.registers(72_000_000, true).unwrap();
            assert_eq!(hz, 9_000_000);
            assert_eq!(cr1 & 3, bits as u16);
            assert_eq!(cr1 & 0x880, 0x880);
            assert_eq!(cfg.registers(8_000_000, false).unwrap().1, 4_000_000);
        }
        let cfg = Config {
            mode: Mode::Mode0,
            lsb_first: false,
            max_hz: 1,
        };
        assert_eq!(
            cfg.registers(8_000_000, false),
            Err(Error::InvalidFrequency)
        );
    }
}
