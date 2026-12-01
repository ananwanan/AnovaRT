// SPDX-License-Identifier: Apache-2.0
//! Registry-backed bus transactions using the M6 mutex and IRQ event APIs.

pub(super) mod validation;

use super::{
    device_validation::{Driver, MODEL, open_registered, unregister},
    runtime::sync::{self, Mutex},
    signals,
};
#[cfg(feature = "m10-shared-i2c")]
use anova_board::buses::shared::{I2C1_ERROR_IRQ, I2C1_RX, I2C1_TX, I2c1, I2cDmaError, I2cError};
use anova_board::{
    buses::shared::{self as board, Budget, SPI2_RX, SPI2_TX, Spi2, SpiDmaError, SpiError},
    dma,
    irq::Irq,
    rcc::Clocks,
};
use anova_cortex_m::{interrupt, nvic::Priority};
#[cfg(feature = "m10-shared-i2c")]
use anova_device::I2cBus;
use anova_device::{Device, DeviceError as Error, DeviceHandle, DeviceId, Result, SpiBus};
use anova_kernel::time::Deadline;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

const MAX_TRANSFER: usize = 260;
const POLL_STEPS: u32 = 100_000;
static SPI_LOCK: Mutex<()> = Mutex::new(());
#[cfg(feature = "m10-shared-i2c")]
static I2C_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy)]
struct Registration {
    id: DeviceId,
    handle: DeviceHandle,
}

impl Registration {
    fn close(self) -> Result<()> {
        MODEL.close(self.handle)?;
        MODEL.deinit(self.id)?;
        unregister(self.id)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SharedSpi(Registration);

impl SharedSpi {
    /// # Safety
    /// The operator has confirmed the V6 SPI2 wiring and disconnected
    /// external SPI2 devices. Boot enabled the clocks for the profile.
    pub(crate) unsafe fn open(clocks: Clocks, max_hz: u32) -> Result<Self> {
        let (id, handle) = open_registered(
            board::spi_info(),
            Driver::Bus(BusDriver::Spi {
                clocks,
                max_hz,
                device: None,
            }),
            board::SPI2_REQUESTS,
        )?;
        Ok(Self(Registration { id, handle }))
    }

    pub(crate) fn transfer(self, tx: &[u8], rx: &mut [u8], ticks: u32) -> Result<()> {
        let deadline = deadline(ticks)?;
        // Lock before the registry loan. A contender donates priority to the
        // task owning the hardware, including while it waits for an IRQ.
        let _guard = SPI_LOCK.lock_until(deadline).map_err(sync_error)?;
        MODEL.spi_transfer(self.0.handle, tx, rx, deadline.tick())
    }

    pub(crate) fn close(self) -> Result<()> {
        let _guard = SPI_LOCK.lock_until(deadline(100)?).map_err(sync_error)?;
        self.0.close()
    }
}

#[cfg(feature = "m10-shared-i2c")]
#[derive(Clone, Copy)]
pub(crate) struct SharedI2c(Registration);

#[cfg(feature = "m10-shared-i2c")]
impl SharedI2c {
    /// # Safety
    /// Boot enabled I2C1 and DMA1. The operator confirmed the board's
    /// PB6/PB7 wiring, 3V3 external pull-ups and idle bus levels.
    pub(crate) unsafe fn open(clocks: Clocks) -> Result<Self> {
        let (id, handle) = open_registered(
            board::i2c_info(),
            Driver::Bus(BusDriver::I2c {
                clocks,
                device: None,
            }),
            board::I2C1_REQUESTS,
        )?;
        Ok(Self(Registration { id, handle }))
    }

    pub(crate) fn write_read(
        self,
        address: u8,
        tx: &[u8],
        rx: &mut [u8],
        ticks: u32,
    ) -> Result<()> {
        let deadline = deadline(ticks)?;
        let _guard = I2C_LOCK.lock_until(deadline).map_err(sync_error)?;
        MODEL.i2c_write_read(self.0.handle, address, tx, rx, deadline.tick())
    }

    pub(crate) fn close(self) -> Result<()> {
        let _guard = I2C_LOCK.lock_until(deadline(100)?).map_err(sync_error)?;
        self.0.close()
    }
}

fn deadline(ticks: u32) -> Result<Deadline> {
    Deadline::after(crate::m2::ticks(), ticks).ok_or(Error::InvalidArgument)
}

fn sync_error(error: sync::Error) -> Error {
    match error {
        sync::Error::Timeout => Error::Timeout,
        sync::Error::Cancelled => Error::Cancelled,
        sync::Error::WouldBlock | sync::Error::Deadlock => Error::Busy,
        sync::Error::InvalidContext => Error::PermissionDenied,
        sync::Error::CapacityExceeded => Error::CapacityExhausted,
        _ => Error::InvalidState,
    }
}

fn dma_error(error: dma::Error) -> Error {
    match error {
        dma::Error::Active => Error::Faulted,
        dma::Error::Timeout => Error::Timeout,
        dma::Error::Cancelled => Error::Cancelled,
        dma::Error::Count => Error::InvalidArgument,
        _ => Error::Io,
    }
}

fn spi_error(error: SpiError) -> Error {
    match error {
        SpiError::Timeout => Error::Timeout,
        SpiError::InvalidFrequency | SpiError::LengthMismatch => Error::InvalidArgument,
        SpiError::Busy => Error::Busy,
        SpiError::RecoveryFailed => Error::Faulted,
        _ => Error::Io,
    }
}

#[cfg(feature = "m10-shared-i2c")]
fn i2c_error(error: I2cError) -> Error {
    match error {
        I2cError::Timeout => Error::Timeout,
        I2cError::InvalidAddress | I2cError::InvalidClock => Error::InvalidArgument,
        I2cError::Busy | I2cError::StuckScl | I2cError::StuckSda => Error::Busy,
        I2cError::Nack => Error::Nack,
        I2cError::Arbitration => Error::ArbitrationLost,
        _ => Error::Io,
    }
}

pub(super) enum BusDriver {
    Spi {
        clocks: Clocks,
        max_hz: u32,
        device: Option<Spi2>,
    },
    #[cfg(feature = "m10-shared-i2c")]
    I2c {
        clocks: Clocks,
        device: Option<I2c1>,
    },
}

impl Device for BusDriver {
    fn init(&mut self) -> Result<()> {
        match self {
            Self::Spi {
                clocks,
                max_hz,
                device,
            } => {
                // SAFETY: The registry acquired SPI2_REQUESTS before calling
                // init. SharedSpi::open requires the confirmed board routing.
                *device = Some(unsafe { Spi2::new(*clocks, *max_hz) }.map_err(spi_error)?);
            }
            #[cfg(feature = "m10-shared-i2c")]
            Self::I2c { clocks, device } => {
                // SAFETY: Registry claims precede init and SharedI2c::open
                // requires confirmed external pull-ups and board wiring.
                *device = Some(unsafe { I2c1::new(*clocks) }.map_err(i2c_error)?);
            }
        }
        Ok(())
    }

    fn deinit(&mut self) -> Result<()> {
        match self {
            Self::Spi { device, .. } => {
                if let Some(device) = device.take() {
                    device.shutdown();
                }
            }
            #[cfg(feature = "m10-shared-i2c")]
            Self::I2c { device, .. } => {
                if let Some(device) = device.take() {
                    device.shutdown();
                }
            }
        }
        Ok(())
    }

    fn spi(&mut self) -> Option<&mut dyn SpiBus> {
        match self {
            Self::Spi { .. } => Some(self),
            #[cfg(feature = "m10-shared-i2c")]
            _ => None,
        }
    }

    #[cfg(feature = "m10-shared-i2c")]
    fn i2c(&mut self) -> Option<&mut dyn I2cBus> {
        match self {
            Self::I2c { .. } => Some(self),
            _ => None,
        }
    }
}

// Each pair is reserved by the bus's registry loan and controller claims.
// No Rust reference into these arrays is created during hardware access.
static mut SPI_BUFFERS: [[u8; MAX_TRANSFER]; 2] = [[0; MAX_TRANSFER]; 2];
#[cfg(feature = "m10-shared-i2c")]
static mut I2C_BUFFERS: [[u8; MAX_TRANSFER]; 2] = [[0; MAX_TRANSFER]; 2];

impl SpiBus for BusDriver {
    fn transfer(&mut self, tx: &[u8], rx: &mut [u8], deadline: u32) -> Result<()> {
        match self {
            Self::Spi { device, .. } => spi_transfer(
                device.as_mut().ok_or(Error::NotInitialized)?,
                tx,
                rx,
                Deadline::at(deadline),
            ),
            #[cfg(feature = "m10-shared-i2c")]
            _ => Err(Error::Unsupported),
        }
    }
}

fn spi_transfer(bus: &mut Spi2, tx: &[u8], rx: &mut [u8], deadline: Deadline) -> Result<()> {
    let len = tx.len().max(rx.len());
    if len > MAX_TRANSFER || (!tx.is_empty() && !rx.is_empty() && tx.len() != rx.len()) {
        return Err(Error::InvalidArgument);
    }
    if len == 0 {
        return Ok(());
    }
    let source = (&raw mut SPI_BUFFERS).cast::<u8>();
    let destination = source.wrapping_add(MAX_TRANSFER);
    // SAFETY: This registry loan owns the buffers. The last transfer stopped
    // before releasing the loan or the device was quarantined.
    unsafe {
        if tx.is_empty() {
            source.write_bytes(0xff, len);
        } else {
            tx.as_ptr().copy_to_nonoverlapping(source, len);
        }
    }
    IRQ_SPI.run(deadline, |completion| {
        // SAFETY: Both static buffers and DMA routes remain reserved by
        // this transaction. An uncertain stop quarantines the registry slot.
        unsafe { bus.transfer([destination as u32, source as u32], len, completion) }.map_err(
            |error| match error {
                SpiDmaError::Spi(error) => spi_error(error),
                SpiDmaError::Channel(error) => dma_error(error),
            },
        )
    })?;
    // SAFETY: Successful completion confirmed both DMA channels stopped.
    unsafe { destination.copy_to_nonoverlapping(rx.as_mut_ptr(), rx.len()) };
    Ok(())
}

#[cfg(feature = "m10-shared-i2c")]
impl I2cBus for BusDriver {
    fn write_read(&mut self, address: u8, tx: &[u8], rx: &mut [u8], deadline: u32) -> Result<()> {
        let Self::I2c { device, .. } = self else {
            return Err(Error::Unsupported);
        };
        let bus = device.as_mut().ok_or(Error::NotInitialized)?;
        let deadline = Deadline::at(deadline);
        if tx.len().max(rx.len()) > MAX_TRANSFER {
            return Err(Error::InvalidArgument);
        }
        let map_error = |error| match error {
            I2cDmaError::Bus(error) => i2c_error(error),
            I2cDmaError::Channel(error) => dma_error(error),
        };
        if rx.len() >= 2 {
            let destination = (&raw mut I2C_BUFFERS)
                .cast::<u8>()
                .wrapping_add(MAX_TRANSFER);
            IRQ_I2C_RX.run(deadline, |completion| {
                // SAFETY: This loan owns the I2C1 RX buffer and route.
                unsafe { bus.read_dma(address, tx, destination as u32, rx.len(), completion) }
                    .map_err(map_error)
            })?;
            // SAFETY: The channel stopped successfully while the loan is held.
            unsafe { destination.copy_to_nonoverlapping(rx.as_mut_ptr(), rx.len()) };
        } else if rx.is_empty() && !tx.is_empty() {
            let source = (&raw mut I2C_BUFFERS).cast::<u8>();
            // SAFETY: The I2C1 TX buffer is exclusively loaned and quiescent.
            unsafe { tx.as_ptr().copy_to_nonoverlapping(source, tx.len()) };
            IRQ_I2C_TX.run(deadline, |completion| {
                // SAFETY: This loan owns the I2C1 TX buffer and route.
                unsafe { bus.write_dma(address, source as u32, tx.len(), completion) }
                    .map_err(map_error)
            })?;
        } else {
            let mut byte = [0; 1];
            let mut steps = POLL_STEPS;
            let expired = || deadline.remaining(crate::m2::ticks()) == 0;
            bus.write_read(
                address,
                tx,
                &mut byte[..rx.len()],
                &mut Budget::until(&mut steps, &expired),
            )
            .map_err(i2c_error)?;
            rx.copy_from_slice(&byte[..rx.len()]);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct DmaRoute {
    channel: dma::Channel,
    complete: u32,
}

impl DmaRoute {
    const SPI_RX: Self = Self {
        channel: SPI2_RX,
        complete: 1,
    };
    const SPI_TX: Self = Self {
        channel: SPI2_TX,
        complete: 2,
    };
    #[cfg(feature = "m10-shared-i2c")]
    const I2C_RX: Self = Self {
        channel: I2C1_RX,
        complete: 4,
    };
    #[cfg(feature = "m10-shared-i2c")]
    const I2C_TX: Self = Self {
        channel: I2C1_TX,
        complete: 8,
    };

    const fn error(self) -> u32 {
        self.complete << 8
    }
}

const I2C_BUS_ERROR: u32 = 1 << 16;
static ACTIVE_ROUTES: AtomicU32 = AtomicU32::new(0);

const IRQ_SPI: TransferIrqs = TransferIrqs {
    routes: &[DmaRoute::SPI_RX, DmaRoute::SPI_TX],
    error_irq: None,
};
#[cfg(feature = "m10-shared-i2c")]
const IRQ_I2C_RX: TransferIrqs = TransferIrqs {
    routes: &[DmaRoute::I2C_RX],
    error_irq: Irq::new(I2C1_ERROR_IRQ),
};
#[cfg(feature = "m10-shared-i2c")]
const IRQ_I2C_TX: TransferIrqs = TransferIrqs {
    routes: &[DmaRoute::I2C_TX],
    error_irq: Irq::new(I2C1_ERROR_IRQ),
};

struct TransferIrqs {
    routes: &'static [DmaRoute],
    error_irq: Option<Irq>,
}

impl TransferIrqs {
    fn lines(&self) -> impl Iterator<Item = Irq> + '_ {
        self.routes
            .iter()
            .map(|route| Irq::new(route.channel.irq()).unwrap())
            .chain(self.error_irq)
    }

    fn run(
        &self,
        deadline: Deadline,
        transfer: impl FnOnce(&mut dma::Completion<'_>) -> Result<()>,
    ) -> Result<()> {
        let expired = || deadline.remaining(crate::m2::ticks()) == 0;
        if expired() {
            return Err(Error::Timeout);
        }
        let done = self
            .routes
            .iter()
            .fold(0, |bits, route| bits | route.complete);
        let error = if self.error_irq.is_some() {
            I2C_BUS_ERROR
        } else {
            0
        };
        let active = done | error;
        let mask = active | (done << 8);
        let event = signals().bus_event;
        event.clear(mask).map_err(sync_error)?;
        interrupt::critical_section(|| {
            for line in self.lines() {
                line.disable();
                line.clear_pending();
                line.set_priority(Priority::new(3).unwrap());
            }
        });
        let mut steps = POLL_STEPS;
        let mut wait = || {
            // DMA and peripheral requests are already enabled. Keep any
            // pending status from before the task begins to wait.
            interrupt::critical_section(|| {
                ACTIVE_ROUTES.fetch_or(active, Relaxed);
                for line in self.lines() {
                    line.enable();
                }
            });
            let result = (|| {
                let mut seen = 0;
                while seen & done != done {
                    let bits =
                        event
                            .wait_any_until(mask, deadline)
                            .map_err(|error| match error {
                                sync::Error::Timeout => dma::Error::Timeout,
                                sync::Error::Cancelled => dma::Error::Cancelled,
                                _ => dma::Error::Transfer,
                            })?;
                    seen |= bits;
                    if seen & !done != 0 {
                        return Err(dma::Error::Transfer);
                    }
                }
                Ok(())
            })();
            interrupt::critical_section(|| {
                for line in self.lines() {
                    line.disable();
                }
                ACTIVE_ROUTES.fetch_and(!active, Relaxed);
            });
            result
        };
        let result = transfer(&mut dma::Completion {
            poll: Budget::until(&mut steps, &expired),
            irq: Some(&mut wait),
        });
        // All hardware completion sources are now disabled. Drain stale NVIC
        // and scheduler state before another task can take the bus.
        for line in self.lines() {
            line.clear_pending();
        }
        let cleared = event.clear(mask).map_err(sync_error);
        result.and(cleared)
    }
}

#[unsafe(no_mangle)]
extern "C" fn m10_bus_dma_irq(index: u32) {
    let route = match index {
        14 => DmaRoute::SPI_RX,
        15 => DmaRoute::SPI_TX,
        #[cfg(feature = "m10-shared-i2c")]
        16 => DmaRoute::I2C_TX,
        #[cfg(feature = "m10-shared-i2c")]
        17 => DmaRoute::I2C_RX,
        _ => return,
    };
    if ACTIVE_ROUTES.load(Relaxed) & route.complete == 0 {
        #[cfg(feature = "m10-dma-irq")]
        if index == 14 {
            // The legacy DMA-only validation runs before shared device init.
            super::dma_validation::m10_dma_irq();
        }
        return;
    }
    // SAFETY: The scheduler-side transfer published ownership and enabled
    // this line only during its wait. Setup and teardown exclude this ISR.
    let events = unsafe { dma::DmaChannel::take_irq(route.channel) };
    let bits = if events & dma::TRANSFER_ERROR != 0 {
        route.error()
    } else if events & dma::COMPLETE != 0 {
        route.complete
    } else {
        return;
    };
    let _ = signals().bus_event.set_from_isr(bits);
}

#[cfg(feature = "m10-shared-i2c")]
#[unsafe(no_mangle)]
extern "C" fn m10_bus_i2c_error_irq() {
    // SAFETY: The route is live only in the owned I2C1 DMA data phase.
    if ACTIVE_ROUTES.load(Relaxed) & I2C_BUS_ERROR != 0 && unsafe { board::take_i2c1_error() } {
        let _ = signals().bus_event.set_from_isr(I2C_BUS_ERROR);
    }
}
