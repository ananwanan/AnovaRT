// SPDX-License-Identifier: Apache-2.0
//! Elite ME V6 bindings for the scheduled SPI2 and I2C1 devices.

use super::{Clocks, Peripheral, Rcc, dma, pin, spi};
use anova_device::{DeviceCapabilities, DeviceClass, DeviceInfo, DeviceName, Request, Resource};
use anova_stm32f1::gpio::{Gpio, Mode, Speed};

#[cfg(feature = "m10-shared-i2c")]
pub use anova_stm32f1::i2c::{DmaError as I2cDmaError, Error as I2cError};
pub use anova_stm32f1::poll::Budget;
pub use anova_stm32f1::spi::{DmaError as SpiDmaError, Error as SpiError};

pub const SPI2_RX: dma::Channel = dma::Request::Spi2Rx.channel();
pub const SPI2_TX: dma::Channel = dma::Request::Spi2Tx.channel();
#[cfg(feature = "m10-shared-i2c")]
pub const I2C1_RX: dma::Channel = dma::Request::I2c1Rx.channel();
#[cfg(feature = "m10-shared-i2c")]
pub const I2C1_TX: dma::Channel = dma::Request::I2c1Tx.channel();
#[cfg(feature = "m10-shared-i2c")]
pub const I2C1_ERROR_IRQ: u8 = 32;

const fn gpio_b(pin: u8) -> Request {
    Request::exclusive(Resource::Gpio { port: 1, pin })
}

const fn dma_channel(channel: dma::Channel) -> Request {
    Request::exclusive(Resource::Dma(channel.resource_id()))
}

const fn irq(number: u8) -> Request {
    Request::exclusive(Resource::Interrupt(number as u16 + 16))
}

// ClockGate keys 0x100+n are APB1 gates, 0x200+n are AHB gates.
const DMA1_GATE: Request = Request::shared_gate(0x200, 1);
const GPIOB_GATE: Request = Request::shared_gate(3, 1);

pub const SPI2_REQUESTS: &[Request] = &[
    gpio_b(12),
    gpio_b(13),
    gpio_b(14),
    gpio_b(15),
    GPIOB_GATE,
    DMA1_GATE,
    Request::exclusive(Resource::ClockGate(0x100 + 14)),
    Request::exclusive(Resource::Peripheral(0x3800)),
    Request::exclusive(Resource::Mmio {
        start: 0x4000_3800,
        length: 0x400,
    }),
    dma_channel(SPI2_RX),
    dma_channel(SPI2_TX),
    irq(SPI2_RX.irq()),
    irq(SPI2_TX.irq()),
];

#[cfg(feature = "m10-shared-i2c")]
pub const I2C1_REQUESTS: &[Request] = &[
    gpio_b(6),
    gpio_b(7),
    GPIOB_GATE,
    DMA1_GATE,
    Request::exclusive(Resource::ClockGate(0x100 + 21)),
    Request::exclusive(Resource::Peripheral(0x5400)),
    Request::exclusive(Resource::Mmio {
        start: 0x4000_5400,
        length: 0x400,
    }),
    dma_channel(I2C1_RX),
    dma_channel(I2C1_TX),
    irq(I2C1_RX.irq()),
    irq(I2C1_TX.irq()),
    irq(I2C1_ERROR_IRQ),
];

pub fn spi_info() -> DeviceInfo {
    DeviceInfo {
        name: DeviceName::new("spi2").unwrap(),
        class: DeviceClass::Bus,
        capabilities: DeviceCapabilities::SPI,
    }
}

#[cfg(feature = "m10-shared-i2c")]
pub fn i2c_info() -> DeviceInfo {
    DeviceInfo {
        name: DeviceName::new("i2c1").unwrap(),
        class: DeviceClass::Bus,
        capabilities: DeviceCapabilities::I2C,
    }
}

/// The gates remain available for the lifetime of this firmware profile.
pub fn enable_clocks(rcc: &mut Rcc) {
    rcc.enable(Peripheral::Spi2);
    rcc.enable(Peripheral::Dma1);
    #[cfg(feature = "m10-shared-i2c")]
    rcc.enable(Peripheral::I2c1);
}

/// SPI2 with the verified PB12 select for the board's U6 SPI NOR.
pub struct Spi2 {
    bus: spi::Spi,
    device: spi::Device,
    pins: [Gpio; 3],
    channels: [dma::DmaChannel; 2],
}

impl Spi2 {
    /// # Safety
    /// Hold SPI2_REQUESTS and keep the clocks enabled. The operator must
    /// confirm the V6 route and disconnect external SPI2 accessories.
    pub unsafe fn new(clocks: Clocks, max_hz: u32) -> Result<Self, SpiError> {
        let config = spi::Config {
            mode: spi::Mode::Mode0,
            lsb_first: false,
            max_hz,
        };
        // SAFETY: The owner holds SPI2 and its clock and route.
        let (bus, _) =
            unsafe { spi::Spi::new(spi::Instance::Spi2, clocks.pclk1_hz, config, false) }?;
        // SAFETY: All four GPIOs are exclusively claimed. CS starts inactive.
        let (device, pins, channels) = unsafe {
            let cs = Gpio::configure(pin(12), Mode::PushPull(Speed::Mhz2, true));
            let pins = [
                Gpio::configure(pin(13), Mode::AlternatePushPull(Speed::Mhz2, false)),
                Gpio::configure(pin(14), Mode::Floating),
                Gpio::configure(pin(15), Mode::AlternatePushPull(Speed::Mhz2, false)),
            ];
            (
                spi::Device::new(cs, config, false),
                pins,
                [SPI2_RX, SPI2_TX].map(|channel| dma::DmaChannel::from_claim(channel)),
            )
        };
        Ok(Self {
            bus,
            device,
            pins,
            channels,
        })
    }

    /// # Safety
    /// The two addresses name disjoint, live DMA buffers through confirmed
    /// stop. The caller owns the matching completion routes and follows
    /// their setup and teardown contract.
    pub unsafe fn transfer(
        &mut self,
        addresses: [u32; 2],
        len: usize,
        completion: &mut dma::Completion<'_>,
    ) -> Result<(), SpiDmaError> {
        let [rx, tx] = &mut self.channels;
        self.device.transaction(&mut self.bus, |bus| {
            // SAFETY: This driver owns both mapped channels. The caller
            // keeps both buffers and the completion routes reserved.
            unsafe { bus.transfer_dma_with([rx, tx], addresses, len, completion) }
        })
    }

    pub fn shutdown(self) {
        self.bus.shutdown();
        // SAFETY: These are the board's idle states. The claims are still held.
        unsafe {
            self.device.release().release(Mode::PullUp);
            for pin in self.pins {
                pin.release(Mode::Floating);
            }
        }
    }
}

#[cfg(feature = "m10-shared-i2c")]
pub use i2c1::{I2c1, take_i2c1_error};

#[cfg(feature = "m10-shared-i2c")]
mod i2c1 {
    use super::*;
    use anova_stm32f1::i2c::{DmaPhase, I2c, Instance};

    pub struct I2c1 {
        bus: I2c,
        pins: [Gpio; 2],
        channels: [dma::DmaChannel; 2],
    }

    impl I2c1 {
        /// # Safety
        /// Hold I2C1_REQUESTS and keep the clocks enabled. The operator
        /// must confirm an idle open-drain bus with external 3V3 pull-ups.
        pub unsafe fn new(clocks: Clocks) -> Result<Self, I2cError> {
            let pins = [pin(6), pin(7)];
            // SAFETY: The owner holds both pins. Verify their released
            // state before connecting the peripheral.
            let [scl, sda] = pins.map(|pin| unsafe { Gpio::configure(pin, Mode::Floating) });
            if !scl.input_high() {
                return Err(I2cError::StuckScl);
            }
            if !sda.input_high() {
                return Err(I2cError::StuckSda);
            }
            // SAFETY: Both GPIOs are claimed and the open-drain route and
            // pull-ups have been confirmed.
            let (bus, pins, channels) = unsafe {
                let bus = I2c::new(
                    Instance::I2c1,
                    clocks.pclk1_hz,
                    anova_stm32f1::i2c::Speed::Standard88,
                )?;
                let mode = Mode::AlternateOpenDrain(Speed::Mhz2, true);
                (
                    bus,
                    pins.map(|pin| Gpio::configure(pin, mode)),
                    [I2C1_RX, I2C1_TX].map(|channel| dma::DmaChannel::from_claim(channel)),
                )
            };
            Ok(Self {
                bus,
                pins,
                channels,
            })
        }

        pub fn write_read(
            &mut self,
            address: u8,
            tx: &[u8],
            rx: &mut [u8],
            budget: &mut Budget<'_>,
        ) -> Result<(), I2cError> {
            self.bus.write_read_bounded(address, tx, rx, budget)
        }

        /// # Safety
        /// The caller keeps the DMA source and its completion route reserved
        /// through confirmed stop.
        pub unsafe fn write_dma(
            &mut self,
            address: u8,
            buffer: u32,
            len: usize,
            completion: &mut dma::Completion<'_>,
        ) -> Result<(), I2cDmaError> {
            // SAFETY: The contract owns the buffer and the IRQ policy, and
            // this instance owns the mapped write channel.
            unsafe {
                self.bus.transfer_dma_with(
                    address,
                    DmaPhase::Write,
                    &mut self.channels[1],
                    buffer,
                    len,
                    completion,
                )
            }
        }

        /// # Safety
        /// The caller keeps the DMA destination and its completion route
        /// reserved through confirmed stop.
        pub unsafe fn read_dma(
            &mut self,
            address: u8,
            prefix: &[u8],
            buffer: u32,
            len: usize,
            completion: &mut dma::Completion<'_>,
        ) -> Result<(), I2cDmaError> {
            // SAFETY: The contract owns the buffer and the IRQ policy, and
            // this instance owns the mapped read channel.
            unsafe {
                self.bus.transfer_dma_with(
                    address,
                    DmaPhase::Read { prefix },
                    &mut self.channels[0],
                    buffer,
                    len,
                    completion,
                )
            }
        }

        pub fn shutdown(self) {
            self.bus.shutdown();
            for pin in self.pins {
                // SAFETY: I2C is off and its pins are still owned.
                unsafe { pin.release(Mode::Floating) };
            }
        }
    }

    /// # Safety
    /// IRQ operations require a live, owned I2C1 DMA data phase.
    pub unsafe fn take_i2c1_error() -> bool {
        // SAFETY: The active DMA owner has published its installed route.
        unsafe { I2c::take_error_irq(Instance::I2c1) }
    }
}
