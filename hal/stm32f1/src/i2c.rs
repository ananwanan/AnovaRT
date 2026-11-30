// SPDX-License-Identifier: Apache-2.0
//! STM32F1 I2C master timing and polling.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Speed {
    Standard,
    /// Standard-mode timing with the ES0340 repeated START workaround.
    Standard88,
    Fast,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidClock,
    InvalidAddress,
    Busy,
    Timeout,
    Bus,
    Arbitration,
    Nack,
    Overrun,
    StuckScl,
    StuckSda,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Timing {
    pub freq: u16,
    pub ccr: u16,
    pub trise: u16,
}

impl Timing {
    pub fn new(pclk: u32, speed: Speed) -> Result<Self, Error> {
        if !(2_000_000..=36_000_000).contains(&pclk) || !pclk.is_multiple_of(1_000_000) {
            return Err(Error::InvalidClock);
        }
        let freq = (pclk / 1_000_000) as u16;
        if speed == Speed::Fast && freq < 4 {
            return Err(Error::InvalidClock);
        }
        let (ccr, trise) = match speed {
            Speed::Standard => (pclk.div_ceil(200_000).max(4) as u16, freq + 1),
            Speed::Standard88 => (pclk.div_ceil(176_000).max(4) as u16, freq + 1),
            Speed::Fast => (0x8000 | pclk.div_ceil(1_200_000) as u16, freq * 3 / 10 + 1),
        };
        Ok(Self { freq, ccr, trise })
    }
}

#[cfg(target_os = "none")]
mod hardware {
    use super::*;
    use crate::dma;
    use anova_cortex_m::interrupt::critical_section;

    const PE: u16 = 1;
    const START: u16 = 1 << 8;
    const STOP: u16 = 1 << 9;
    const ACK: u16 = 1 << 10;
    const POS: u16 = 1 << 11;
    const SWRST: u16 = 1 << 15;
    const SB: u16 = 1;
    const ADDR: u16 = 2;
    const BTF: u16 = 4;
    const RXNE: u16 = 1 << 6;
    const TXE: u16 = 1 << 7;
    const CR1: usize = 0;
    const DR: usize = 0x10;
    const SR1: usize = 0x14;
    const SR2: usize = 0x18;

    #[derive(Clone, Copy)]
    pub enum Instance {
        I2c1,
        I2c2,
    }

    pub struct I2c {
        base: usize,
        timing: Timing,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub enum DmaError {
        Bus(Error),
        Channel(dma::Error),
    }

    pub enum DmaPhase<'a> {
        Write,
        Read { prefix: &'a [u8] },
    }

    impl I2c {
        /// # Safety
        /// The caller owns the selected clocked peripheral and has configured its
        /// open-drain pins and pull-ups for the requested bus speed.
        pub unsafe fn new(instance: Instance, pclk: u32, speed: Speed) -> Result<Self, Error> {
            let timing = Timing::new(pclk, speed)?;
            let base = match instance {
                Instance::I2c1 => 0x4000_5400,
                Instance::I2c2 => 0x4000_5800,
            };
            let mut bus = Self { base, timing };
            bus.reset();
            Ok(bus)
        }

        pub fn shutdown(mut self) {
            self.write_reg(CR1, 0);
        }

        /// Runs an I2C transaction with a DMA data phase. Read requires at
        /// least two bytes for the STM32F1 LAST behavior.
        ///
        /// # Safety
        /// The caller owns the dedicated channel and all addressed bytes.
        /// The buffer must remain owned and valid even if stop fails or the
        /// calling task exits.
        pub unsafe fn transfer_dma(
            &mut self,
            address: u8,
            phase: DmaPhase<'_>,
            channel: &mut dma::DmaChannel,
            memory: u32,
            count: usize,
            budget: &mut u32,
        ) -> Result<(), DmaError> {
            let read = matches!(phase, DmaPhase::Read { .. });
            if read && count < 2 {
                return Err(DmaError::Channel(dma::Error::Count));
            }
            let request = match (self.base, read) {
                (0x4000_5400, false) => dma::Request::I2c1Tx,
                (0x4000_5400, true) => dma::Request::I2c1Rx,
                (_, false) => dma::Request::I2c2Tx,
                (_, true) => dma::Request::I2c2Rx,
            };
            let config = dma::Config {
                direction: dma::Direction::Peripheral(request),
                width: dma::Width::Byte,
                memory_increment: true,
                peripheral_increment: false,
                circular: false,
                priority: dma::Priority::High,
                interrupts: false,
                half_interrupt: false,
            };
            self.wait_idle(address, budget).map_err(DmaError::Bus)?;
            // SAFETY: Request mapping and range are checked by start. The
            // caller owns the buffer and hardware channel through shutdown.
            unsafe { channel.start(&config, count, memory, request.register()) }
                .map_err(DmaError::Channel)?;
            let result = (|| {
                if let DmaPhase::Read { prefix } = phase {
                    if !prefix.is_empty() {
                        self.transmit(address, prefix, budget)
                            .map_err(DmaError::Bus)?;
                    }
                    self.write_reg(CR1, PE | ACK);
                }
                self.address(address, read, budget).map_err(DmaError::Bus)?;
                self.write_reg(4, self.timing.freq | (1 << 11) | (u16::from(read) << 12));
                self.clear_addr();
                loop {
                    Self::check_errors(self.read_reg(SR1)).map_err(DmaError::Bus)?;
                    let events = channel.events();
                    if events & 8 != 0 {
                        return Err(DmaError::Channel(dma::Error::Transfer));
                    }
                    if events & 2 != 0 {
                        break;
                    }
                    if *budget == 0 {
                        return Err(DmaError::Channel(dma::Error::Timeout));
                    }
                    *budget -= 1;
                }
                if !read {
                    self.wait(BTF, budget).map_err(DmaError::Bus)?;
                }
                Ok(())
            })();
            self.write_reg(4, self.timing.freq);
            let stopped = channel.stop().map_err(DmaError::Channel);
            let result = stopped.and(result).and_then(|()| {
                self.write_reg(CR1, PE | STOP);
                self.wait_stop(budget).map_err(DmaError::Bus)
            });
            if let Err(error) = result {
                self.abort(error == DmaError::Bus(Error::Arbitration), budget);
            }
            result
        }

        /// With no read buffer, this writes (or performs an address-only probe).
        /// With both buffers present, the address phases share a repeated START.
        pub fn write_read(
            &mut self,
            address: u8,
            tx: &[u8],
            rx: &mut [u8],
            budget: &mut u32,
        ) -> Result<(), Error> {
            self.wait_idle(address, budget)?;
            let result = (|| {
                if !tx.is_empty() || rx.is_empty() {
                    self.transmit(address, tx, budget)?;
                }
                if rx.is_empty() {
                    self.write_reg(CR1, PE | STOP);
                } else {
                    self.receive(address, rx, budget)?;
                }
                self.wait_stop(budget)
            })();
            if let Err(error) = result {
                self.abort(error == Error::Arbitration, budget);
            }
            result
        }

        fn wait_idle(&self, address: u8, budget: &mut u32) -> Result<(), Error> {
            if !(0x08..=0x77).contains(&address) {
                return Err(Error::InvalidAddress);
            }
            while self.read_reg(SR2) & 2 != 0 {
                if *budget == 0 {
                    return Err(Error::Busy);
                }
                *budget -= 1;
            }
            Ok(())
        }

        fn wait_stop(&mut self, budget: &mut u32) -> Result<(), Error> {
            while self.read_reg(CR1) & STOP != 0 {
                if *budget == 0 {
                    return Err(Error::Timeout);
                }
                *budget -= 1;
            }
            self.write_reg(CR1, PE);
            Ok(())
        }

        fn abort(&mut self, arbitration_lost: bool, budget: &mut u32) {
            if !arbitration_lost && self.read_reg(SR2) & 1 != 0 {
                self.write_reg(CR1, PE | STOP);
                let _ = self.wait_stop(budget);
            }
            self.reset();
        }

        fn transmit(&mut self, address: u8, tx: &[u8], budget: &mut u32) -> Result<(), Error> {
            self.address(address, false, budget)?;
            self.clear_addr();
            for &byte in tx {
                self.wait(TXE, budget)?;
                self.write_reg(DR, byte.into());
            }
            if !tx.is_empty() {
                self.wait(BTF, budget)?;
            }
            Ok(())
        }

        fn receive(&mut self, address: u8, rx: &mut [u8], budget: &mut u32) -> Result<(), Error> {
            let control = PE | if rx.len() == 2 { POS } else { 0 } | ACK;
            self.write_reg(CR1, control);
            self.address(address, true, budget)?;
            match rx {
                [byte] => {
                    critical_section(|| {
                        self.write_reg(CR1, PE);
                        self.clear_addr();
                        self.write_reg(CR1, PE | STOP);
                    });
                    self.wait(RXNE, budget)?;
                    *byte = self.read_reg(DR) as u8;
                }
                [first, second] => {
                    critical_section(|| {
                        self.clear_addr();
                        self.write_reg(CR1, PE | POS);
                    });
                    self.wait(BTF, budget)?;
                    critical_section(|| {
                        self.write_reg(CR1, PE | POS | STOP);
                        *first = self.read_reg(DR) as u8;
                        *second = self.read_reg(DR) as u8;
                    });
                }
                _ => {
                    self.clear_addr();
                    let (head, tail) = rx.split_at_mut(rx.len() - 3);
                    for byte in head {
                        self.wait(BTF, budget)?;
                        *byte = self.read_reg(DR) as u8;
                    }
                    self.wait(BTF, budget)?;
                    self.write_reg(CR1, PE);
                    tail[0] = self.read_reg(DR) as u8;
                    self.wait(BTF, budget)?;
                    critical_section(|| {
                        self.write_reg(CR1, PE | STOP);
                        tail[1] = self.read_reg(DR) as u8;
                        tail[2] = self.read_reg(DR) as u8;
                    });
                }
            }
            Ok(())
        }

        fn address(&mut self, address: u8, read: bool, budget: &mut u32) -> Result<(), Error> {
            self.write_reg(CR1, self.read_reg(CR1) | START);
            self.wait(SB, budget)?;
            self.write_reg(DR, u16::from(address) * 2 + u16::from(read));
            self.wait(ADDR, budget)
        }

        fn clear_addr(&self) {
            let _ = self.read_reg(SR1);
            let _ = self.read_reg(SR2);
        }

        fn wait(&self, mask: u16, budget: &mut u32) -> Result<(), Error> {
            while *budget != 0 {
                *budget -= 1;
                let status = self.read_reg(SR1);
                Self::check_errors(status)?;
                if status & mask != 0 {
                    return Ok(());
                }
            }
            Err(Error::Timeout)
        }

        fn check_errors(status: u16) -> Result<(), Error> {
            for (bit, error) in [
                (9, Error::Arbitration),
                (8, Error::Bus),
                (10, Error::Nack),
                (11, Error::Overrun),
            ] {
                if status & (1 << bit) != 0 {
                    return Err(error);
                }
            }
            Ok(())
        }

        fn reset(&mut self) {
            self.write_reg(CR1, SWRST);
            self.write_reg(CR1, 0);
            self.write_reg(4, self.timing.freq);
            self.write_reg(8, 1 << 14);
            self.write_reg(0x1c, self.timing.ccr);
            self.write_reg(0x20, self.timing.trise);
            self.write_reg(CR1, PE);
        }

        fn read_reg(&self, offset: usize) -> u16 {
            // SAFETY: All offsets used here identify aligned I2C registers.
            unsafe { core::ptr::read_volatile(core::ptr::without_provenance(self.base + offset)) }
        }

        fn write_reg(&mut self, offset: usize, value: u16) {
            // SAFETY: The instance exclusively owns the aligned I2C registers.
            unsafe {
                core::ptr::write_volatile(
                    core::ptr::without_provenance_mut(self.base + offset),
                    value,
                )
            }
        }
    }
}

#[cfg(target_os = "none")]
pub use hardware::{DmaError, DmaPhase, I2c, Instance};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_on_both_clock_profiles() {
        assert_eq!(
            Timing::new(8_000_000, Speed::Standard),
            Ok(Timing {
                freq: 8,
                ccr: 40,
                trise: 9
            })
        );
        assert_eq!(
            Timing::new(36_000_000, Speed::Standard),
            Ok(Timing {
                freq: 36,
                ccr: 180,
                trise: 37
            })
        );
        assert_eq!(
            Timing::new(8_000_000, Speed::Fast),
            Ok(Timing {
                freq: 8,
                ccr: 0x8007,
                trise: 3
            })
        );
        assert_eq!(
            Timing::new(36_000_000, Speed::Fast),
            Ok(Timing {
                freq: 36,
                ccr: 0x801e,
                trise: 11
            })
        );
        assert_eq!(
            Timing::new(2_000_000, Speed::Fast),
            Err(Error::InvalidClock)
        );
    }
}
