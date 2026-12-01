// SPDX-License-Identifier: Apache-2.0
//! Non-destructive probes for the Elite ME V6 onboard bus devices.

use crate::rcc::{Clocks, Peripheral, Rcc};
use anova_device::{Owner, Request, Resource, ResourceManager};
use anova_stm32f1::{
    dma,
    gpio::{Gpio, Mode, Pin, Port, Speed},
    i2c, spi,
};

#[cfg(feature = "m10-shared-bus")]
pub mod shared;

const PINS: [u8; 6] = [6, 7, 12, 13, 14, 15];

#[derive(Debug)]
pub struct Probe {
    pub jedec: Result<[u8; 3], spi::Error>,
    pub jedec_dma: Result<[u8; 3], spi::DmaError>,
    pub eeprom: Result<(), i2c::Error>,
    pub eeprom_dma: Result<(), i2c::DmaError>,
    pub dma_copy: Result<(), dma::Error>,
}

const COPY_CHANNEL: dma::Channel = match dma::Channel::new(1, 1) {
    Some(channel) => channel,
    None => unreachable!(),
};
static mut SOURCE: [u32; 64] = [0; 64];
static mut DESTINATION: [u32; 64] = [0; 64];

fn pin(number: u8) -> Pin {
    Pin::new(Port::B, number).unwrap()
}

/// Runs a JEDEC ID command and compares repeat EEPROM reads across receive sizes.
///
/// # Safety
/// Use on the Elite ME V6 with external SPI modules disconnected, I2C pull-ups
/// verified and no alternate drivers of PB6/PB7 or PB12–PB15. The caller
/// supplies the shared board resource manager and exclusive RCC access.
/// Serialize this probe against itself and all other DMA1 clock users.
pub unsafe fn probe<const N: usize>(
    rcc: &mut Rcc,
    clocks: Clocks,
    resources: &mut ResourceManager<N>,
    owner: Owner,
) -> anova_device::Result<Probe> {
    let pins = PINS.map(|pin| Resource::Gpio {
        port: Port::B.index(),
        pin,
    });
    let spi_resource = Resource::Peripheral(0x3800);
    let i2c_resource = Resource::Peripheral(0x5400);
    let spi_rx = dma::Request::Spi2Rx.channel();
    let spi_tx = dma::Request::Spi2Tx.channel();
    let i2c_rx = dma::Request::I2c1Rx.channel();
    let i2c_tx = dma::Request::I2c1Tx.channel();
    let claimed = [
        pins[0],
        pins[1],
        pins[2],
        pins[3],
        pins[4],
        pins[5],
        spi_resource,
        i2c_resource,
        Resource::Dma(COPY_CHANNEL.resource_id()),
        Resource::Dma(spi_rx.resource_id()),
        Resource::Dma(spi_tx.resource_id()),
        Resource::Dma(i2c_rx.resource_id()),
        Resource::Dma(i2c_tx.resource_id()),
    ];
    resources.claim_all(owner, &claimed.map(Request::exclusive))?;
    rcc.enable(Peripheral::GpioB);
    rcc.enable(Peripheral::Spi2);
    rcc.enable(Peripheral::I2c1);
    rcc.enable(Peripheral::Dma1);
    // SAFETY: The atomic claims establish ownership and the caller verifies the physical routing.
    let output = unsafe {
        rcc.reset_bus(Peripheral::Spi2);
        rcc.reset_bus(Peripheral::I2c1);
        let (jedec, jedec_dma) = flash(clocks, spi_rx, spi_tx);
        let (eeprom, eeprom_dma) = eeprom(clocks, i2c_rx, i2c_tx);
        Probe {
            jedec,
            jedec_dma,
            eeprom,
            eeprom_dma,
            dma_copy: dma_copy(),
        }
    };
    // SAFETY: Both probe functions have shut down their controllers.
    unsafe {
        rcc.disable(Peripheral::Spi2);
        rcc.disable(Peripheral::I2c1);
        rcc.disable(Peripheral::Dma1);
    }
    for resource in claimed {
        resources.release(owner, resource)?;
    }
    Ok(output)
}

unsafe fn dma_copy() -> Result<(), dma::Error> {
    let source = (&raw mut SOURCE).cast::<u32>();
    let destination = (&raw mut DESTINATION).cast::<u32>();
    // SAFETY: The probe is serialized and holds a quiescent channel claim.
    let mut channel = unsafe { dma::DmaChannel::from_claim(COPY_CHANNEL) };
    let config = dma::Config {
        direction: dma::Direction::Copy,
        width: dma::Width::Word,
        memory_increment: true,
        peripheral_increment: true,
        circular: false,
        priority: dma::Priority::Low,
        interrupts: false,
        half_interrupt: false,
    };
    for seed in [0_u32, u32::MAX, 0x1234_5678] {
        let pattern = |i: usize| seed.wrapping_add(i as u32 * 0x0101_0101);
        // SAFETY: Both permanent arrays are exclusively reserved by this
        // probe. No DMA access occurs between successful stop and start.
        unsafe {
            for i in 0..64 {
                source.add(i).write(pattern(i));
                destination.add(i).write(!pattern(i));
            }
            channel.start(&config, 64, destination as u32, source as u32)?;
        }
        let result = channel.finish_polling(&mut 100_000);
        if result == Err(dma::Error::Active) {
            // Keep ownership and avoid further CPU access to either array.
            loop {
                core::hint::spin_loop();
            }
        }
        result?;
        for i in 0..64 {
            // SAFETY: DMA is quiescent and the permanent destination is initialized.
            if unsafe { destination.add(i).read_volatile() } != pattern(i) {
                return Err(dma::Error::Transfer);
            }
        }
    }
    Ok(())
}

unsafe fn flash(
    clocks: Clocks,
    rx: dma::Channel,
    tx: dma::Channel,
) -> (Result<[u8; 3], spi::Error>, Result<[u8; 3], spi::DmaError>) {
    let cfg = spi::Config {
        mode: spi::Mode::Mode0,
        lsb_first: false,
        max_hz: 1_000_000,
    };
    // SAFETY: The caller owns the clocked and reset SPI2 block and its route.
    let (mut bus, _) =
        match unsafe { spi::Spi::new(spi::Instance::Spi2, clocks.pclk1_hz, cfg, false) } {
            Ok(bus) => bus,
            Err(error) => return (Err(error), Err(spi::DmaError::Spi(error))),
        };
    // SAFETY: All pins are claimed and the V6 schematic specifies their direction.
    let [cs, sck, miso, mosi] = unsafe {
        [
            Gpio::configure(pin(12), Mode::PushPull(Speed::Mhz2, true)),
            Gpio::configure(pin(13), Mode::AlternatePushPull(Speed::Mhz2, false)),
            Gpio::configure(pin(14), Mode::Floating),
            Gpio::configure(pin(15), Mode::AlternatePushPull(Speed::Mhz2, false)),
        ]
    };
    // SAFETY: PB12 is an inactive active-low select for U6.
    let mut flash = unsafe { spi::Device::new(cs, cfg, false) };
    let result = flash.transaction(&mut bus, |bus| {
        let mut budget = 100_000;
        let mut id = [0; 3];
        bus.transfer8(&[0x9f], &mut [], &mut budget)?;
        bus.transfer8(&[], &mut id, &mut budget)?;
        Ok(id)
    });
    let dma_result = if let Err(error) = result {
        Err(spi::DmaError::Spi(error))
    } else {
        // SAFETY: CS and the dedicated channel claims are held by this probe.
        let result = flash.transaction(&mut bus, |bus| unsafe { flash_dma(bus, rx, tx) });
        if result == Err(spi::DmaError::Channel(dma::Error::Active)) {
            loop {
                core::hint::spin_loop();
            }
        }
        result
    };
    bus.shutdown();
    // SAFETY: SPI is off and this probe still owns the GPIOs. Keep CS
    // pulled high when switching it to input.
    unsafe {
        flash.release().release(Mode::PullUp);
        sck.release(Mode::Floating);
        miso.release(Mode::Floating);
        mosi.release(Mode::Floating);
    }
    (result, dma_result)
}

unsafe fn flash_dma(
    bus: &mut spi::Spi,
    rx: dma::Channel,
    tx: dma::Channel,
) -> Result<[u8; 3], spi::DmaError> {
    let source = (&raw mut SOURCE).cast::<u8>();
    let destination = (&raw mut DESTINATION).cast::<u8>();
    // SAFETY: Both channels and static buffers are reserved by this probe.
    let result = unsafe {
        source.cast::<[u8; 4]>().write([0x9f, 0xff, 0xff, 0xff]);
        let mut rx = dma::DmaChannel::from_claim(rx);
        let mut tx = dma::DmaChannel::from_claim(tx);
        bus.transfer_dma(
            [&mut rx, &mut tx],
            [destination as u32, source as u32],
            4,
            &mut 100_000,
        )
    };
    result?;
    // SAFETY: Both channels have stopped and the arrays remain valid.
    let bytes = unsafe { destination.cast::<[u8; 4]>().read_volatile() };
    Ok([bytes[1], bytes[2], bytes[3]])
}

unsafe fn eeprom(
    clocks: Clocks,
    rx: dma::Channel,
    tx: dma::Channel,
) -> (Result<(), i2c::Error>, Result<(), i2c::DmaError>) {
    // SAFETY: The caller owns the clocked and reset I2C1 block.
    let (mut bus, [scl, sda]) = match unsafe { eeprom_bus(clocks) } {
        Ok(bus) => bus,
        Err(error) => return (Err(error), Err(i2c::DmaError::Bus(error))),
    };
    let mut expected = [0; 32];
    let result = (|| {
        let mut actual = [0; 32];
        bus.write_read(0x50, &[0], &mut expected, &mut 100_000)?;
        for size in [1, 2, 3, 32] {
            bus.write_read(0x50, &[0], &mut actual[..size], &mut 100_000)?;
            if actual[..size] != expected[..size] {
                return Err(i2c::Error::Bus);
            }
        }
        Ok(())
    })();
    let dma_result = match result {
        // SAFETY: Both dedicated channels and the two permanent buffers are reserved.
        Ok(()) => unsafe { eeprom_dma(&mut bus, rx, tx, &expected) },
        Err(error) => Err(i2c::DmaError::Bus(error)),
    };
    bus.shutdown();
    // SAFETY: I2C is off and this probe still owns both pins.
    unsafe {
        scl.release(Mode::Floating);
        sda.release(Mode::Floating);
    }
    (result, dma_result)
}

unsafe fn eeprom_bus(clocks: Clocks) -> Result<(i2c::I2c, [Gpio; 2]), i2c::Error> {
    let mode = Mode::AlternateOpenDrain(Speed::Mhz2, true);
    // SAFETY: The caller owns the clocked controller and both open-drain lines.
    let mut bus =
        unsafe { i2c::I2c::new(i2c::Instance::I2c1, clocks.pclk1_hz, i2c::Speed::Standard88)? };
    // SAFETY: The probe owns PB6 and PB7 and verifies pull-ups before entry.
    let mut lines = unsafe { [Gpio::configure(pin(6), mode), Gpio::configure(pin(7), mode)] };
    let probe = bus.write_read(0x50, &[], &mut [], &mut 100_000);
    if probe == Err(i2c::Error::Busy) {
        bus.shutdown();
        // SAFETY: I2C is disabled and both lines are exclusively owned.
        unsafe { recover_eeprom(lines)? };
        // SAFETY: Recovery left both lines released. Ownership has not changed.
        lines = unsafe { [Gpio::configure(pin(6), mode), Gpio::configure(pin(7), mode)] };
        // SAFETY: Reinitialize the same exclusively owned, clocked controller.
        bus =
            unsafe { i2c::I2c::new(i2c::Instance::I2c1, clocks.pclk1_hz, i2c::Speed::Standard88)? };
    } else if let Err(error) = probe {
        bus.shutdown();
        // SAFETY: The controller is disabled and both pins remain owned.
        unsafe {
            for line in lines {
                line.release(Mode::Floating);
            }
        }
        return Err(error);
    }
    Ok((bus, lines))
}

unsafe fn recover_eeprom(lines: [Gpio; 2]) -> Result<(), i2c::Error> {
    let mode = Mode::OpenDrain(Speed::Mhz2, true);
    let [scl, sda] = lines;
    // SAFETY: I2C is disabled, the caller owns both pins, and the board has
    // verified external pull-ups. A high latch only releases the line.
    let [mut scl, mut sda] = unsafe {
        scl.release(mode);
        sda.release(mode);
        [Gpio::configure(pin(6), mode), Gpio::configure(pin(7), mode)]
    };
    let delay = || {
        for _ in 0..512 {
            core::hint::spin_loop();
        }
    };
    let result = (|| {
        delay();
        if !scl.input_high() {
            return Err(i2c::Error::StuckScl);
        }
        if sda.input_high() {
            // Synthesize the transitions required to reset the analog filter.
            sda.set_high(false);
            delay();
            scl.set_high(false);
            delay();
        } else {
            for _ in 0..9 {
                scl.set_high(false);
                delay();
                scl.set_high(true);
                delay();
                if !scl.input_high() {
                    return Err(i2c::Error::StuckScl);
                }
                if sda.input_high() {
                    break;
                }
            }
            if !sda.input_high() {
                return Err(i2c::Error::StuckSda);
            }
            scl.set_high(false);
            delay();
            sda.set_high(false);
            delay();
        }
        scl.set_high(true);
        delay();
        if !scl.input_high() {
            return Err(i2c::Error::StuckScl);
        }
        sda.set_high(true);
        delay();
        if !sda.input_high() {
            return Err(i2c::Error::StuckSda);
        }
        Ok(())
    })();
    // SAFETY: I2C remains disabled and both pins are still owned.
    unsafe {
        scl.release(Mode::Floating);
        sda.release(Mode::Floating);
    }
    result
}

unsafe fn eeprom_dma(
    bus: &mut i2c::I2c,
    rx: dma::Channel,
    tx: dma::Channel,
    expected: &[u8; 32],
) -> Result<(), i2c::DmaError> {
    let source = (&raw mut SOURCE).cast::<u8>();
    let destination = (&raw mut DESTINATION).cast::<[u8; 32]>();
    // SAFETY: The probe owns the mapped channels and permanent buffers. A
    // transmit of one byte sets the EEPROM word address without writing data.
    let result = unsafe {
        source.write(0);
        let mut tx = dma::DmaChannel::from_claim(tx);
        let mut rx = dma::DmaChannel::from_claim(rx);
        bus.transfer_dma(
            0x50,
            i2c::DmaPhase::Write,
            &mut tx,
            source as u32,
            1,
            &mut 100_000,
        )
        .and_then(|()| {
            bus.transfer_dma(
                0x50,
                i2c::DmaPhase::Read { prefix: &[0] },
                &mut rx,
                destination as u32,
                32,
                &mut 100_000,
            )
        })
    };
    if result == Err(i2c::DmaError::Channel(dma::Error::Active)) {
        loop {
            core::hint::spin_loop();
        }
    }
    result?;
    // SAFETY: Successful transfer has confirmed the channel is quiescent.
    if unsafe { destination.read_volatile() } != *expected {
        return Err(i2c::DmaError::Channel(dma::Error::Transfer));
    }
    Ok(())
}
