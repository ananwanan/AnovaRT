// SPDX-License-Identifier: Apache-2.0
//! Board workload for the registry-backed bus path.

use super::{ACTIVE_ROUTES, MAX_TRANSFER, MODEL, SharedSpi, signals};
use crate::scheduled::{CONTROLLER_PEAK, WORKER_PEAK, probe_controller, reclaim, runtime, spawn};
use anova_board::{buses::shared::SPI2_REQUESTS, rcc::Clocks, usart::Usart1};
use anova_cortex_m::interrupt;
use anova_device::{Access, DeviceError as Error, Result};
use anova_kernel::task::{State, TaskId};
use core::{
    fmt::Write,
    sync::atomic::{AtomicU32, Ordering::Relaxed},
};

const TIMEOUT: u32 = 80;
const JEDEC_COMMAND: [u8; 4] = [0x9f, 0xff, 0xff, 0xff];
const JEDEC_ID: [u8; 3] = [0xef, 0x40, 0x18];
const READ_COMMAND: [u8; MAX_TRANSFER] = {
    let mut command = [0xff; MAX_TRANSFER];
    // Read only, starting at offset zero.
    command[0] = 0x03;
    command[1] = 0;
    command[2] = 0;
    command[3] = 0;
    command
};

static mut SPI: Option<SharedSpi> = None;
static mut EXPECTED: [u8; MAX_TRANSFER] = [0; MAX_TRANSFER];
static mut WORKER_RX: [u8; MAX_TRANSFER] = [0; MAX_TRANSFER];
static RESULTS: AtomicU32 = AtomicU32::new(0);
const OWNER_OK: u32 = 1;
const WAITER_OK: u32 = 2;

pub(in crate::m7) fn run(uart: &mut Option<Usart1>, clocks: Clocks) {
    let mut phase = "register";
    let result = validate(clocks, &mut phase);
    let measure = spawn(0, 1, probe_controller, 0);
    reclaim(measure);
    if let Some(uart) = uart {
        let _ = writeln!(
            uart,
            "[M10] SHARED BUS {} {result:?} phase={phase} controller-PSP={} worker-PSP={}\r",
            if result.is_ok() { "PASS" } else { "FAIL" },
            CONTROLLER_PEAK.load(Relaxed),
            WORKER_PEAK.load(Relaxed)
        );
    }
}

fn validate(clocks: Clocks, phase: &mut &'static str) -> Result<()> {
    let baseline = MODEL
        .0
        .with(|table| (table.len(), table.resource_usage().0))?;
    // SAFETY: This explicit profile uses the verified V6 SPI2 route and
    // requires external SPI2 modules disconnected. Boot enabled its clocks.
    let spi = unsafe { SharedSpi::open(clocks, 150_000) }?;
    let checks = (|| {
        ensure(
            MODEL
                .0
                .with(|table| table.resources(spi.0.id).map(Iterator::count))??
                == SPI2_REQUESTS.len(),
        )?;
        validate_spi(spi, phase)?;
        #[cfg(feature = "m10-shared-i2c")]
        {
            *phase = "i2c";
            validate_i2c(clocks)?;
        }
        Ok(())
    })();
    if checks.is_ok() {
        *phase = "close";
    }
    let closed = spi.close();
    checks.and(closed)?;
    ensure(
        MODEL
            .0
            .with(|table| (table.len(), table.resource_usage().0))?
            == baseline,
    )?;
    ensure(spi.transfer(&JEDEC_COMMAND, &mut [0; 4], TIMEOUT) == Err(Error::InvalidHandle))?;
    ensure(ACTIVE_ROUTES.load(Relaxed) == 0 && signals().bus_event.get() == Ok(0))?;
    ensure(runtime::consistent() && runtime::sync::check_exit().is_ok())
}

fn validate_spi(spi: SharedSpi, phase: &mut &'static str) -> Result<()> {
    *phase = "jedec";
    read_jedec(spi)?;
    *phase = "long-read";
    let mut rx = [0; MAX_TRANSFER];
    spi.transfer(&READ_COMMAND, &mut rx, TIMEOUT)?;
    // SAFETY: Publish once while the controller is the sole reader/writer.
    // Workers only copy this handle and compare against the baseline.
    unsafe {
        (&raw mut SPI).write(Some(spi));
        (&raw mut EXPECTED).write(rx);
    }

    // Start without any other timed waits. Use one deadline across the
    // lock and transfer, then prove its expiry crossed the tick wrap.
    interrupt::critical_section(crate::m2::seed_wrap);
    let start = crate::m2::ticks();
    rx.fill(0xa5);
    *phase = "timeout";
    ensure(spi.transfer(&READ_COMMAND, &mut rx, 5) == Err(Error::Timeout))?;
    *phase = "wrap";
    ensure(crate::m2::ticks() < start && rx == [0xa5; MAX_TRANSFER])?;
    *phase = "after-timeout";
    read_jedec(spi)?;

    *phase = "contention";
    RESULTS.store(0, Relaxed);
    let owner = spawn(0, 5, long_reader, 0);
    let owner_blocked = wait_for_dma(owner);
    // Spawning at priority 1 runs the contender before the controller
    // resumes. The lower-priority DMA owner must inherit priority 1.
    let waiter = spawn(1, 1, short_reader, 0);
    let donated =
        runtime::state(waiter) == Ok(State::Blocked) && runtime::task_priority(owner) == Ok(1);
    reclaim(owner);
    reclaim(waiter);
    ensure(owner_blocked && donated && RESULTS.load(Relaxed) == OWNER_OK | WAITER_OK)?;

    *phase = "lock-timeout";
    RESULTS.store(0, Relaxed);
    let owner = spawn(0, 5, long_reader, 0);
    let owner_blocked = wait_for_dma(owner);
    let waiter = spawn(1, 1, short_reader, 1);
    let donated =
        runtime::state(waiter) == Ok(State::Blocked) && runtime::task_priority(owner) == Ok(1);
    reclaim(waiter);
    let revoked = runtime::task_priority(owner) == Ok(5);
    reclaim(owner);
    ensure(owner_blocked && donated && revoked && RESULTS.load(Relaxed) == OWNER_OK | WAITER_OK)?;

    *phase = "cancel";
    RESULTS.store(0, Relaxed);
    let cancelled = spawn(0, 5, long_reader, 1);
    let blocked = wait_for_dma(cancelled);
    let cancelled_in_wait = blocked && runtime::sync::cancel(cancelled).is_ok();
    reclaim(cancelled);
    ensure(cancelled_in_wait && RESULTS.load(Relaxed) == OWNER_OK)?;

    *phase = "after-cancel";
    read_jedec(spi)?;
    // SAFETY: All workers have exited and their stacks are reclaimed.
    unsafe { (&raw mut SPI).write(None) };
    Ok(())
}

fn read_jedec(spi: SharedSpi) -> Result<()> {
    let mut response = [0; 4];
    spi.transfer(&JEDEC_COMMAND, &mut response, TIMEOUT)?;
    ensure(response[1..] == JEDEC_ID)
}

fn wait_for_dma(owner: TaskId) -> bool {
    for _ in 0..5 {
        match runtime::state(owner) {
            Ok(State::Blocked) if ACTIVE_ROUTES.load(Relaxed) != 0 => return true,
            Ok(State::Ready | State::Blocked) => {
                if runtime::sleep_ticks(1).is_err() {
                    break;
                }
            }
            _ => break,
        }
    }
    false
}

extern "C" fn long_reader(cancel: u32) {
    let rx = &raw mut WORKER_RX;
    let expected = &raw const EXPECTED;
    // SAFETY: The controller published the session before spawning. Only
    // this worker uses WORKER_RX and EXPECTED is immutable until it exits.
    let (spi, rx, expected) = unsafe { ((&raw const SPI).read().unwrap(), &mut *rx, &*expected) };
    rx.fill(0xa5);
    let transfer = spi.transfer(&READ_COMMAND, rx, TIMEOUT);
    let valid = if cancel == 0 {
        transfer.is_ok() && rx[4..] == expected[4..]
    } else {
        transfer == Err(Error::Cancelled) && *rx == [0xa5; MAX_TRANSFER]
    };
    if valid && runtime::sync::check_exit().is_ok() {
        RESULTS.fetch_or(OWNER_OK, Relaxed);
    }
}

extern "C" fn short_reader(expire: u32) {
    // SAFETY: The controller published the session before spawning.
    let spi = unsafe { (&raw const SPI).read().unwrap() };
    let valid = if expire == 0 {
        read_jedec(spi).is_ok()
    } else {
        let mut rx = [0xa5; 4];
        spi.transfer(&JEDEC_COMMAND, &mut rx, 3) == Err(Error::Timeout) && rx == [0xa5; 4]
    };
    if valid && runtime::sync::check_exit().is_ok() {
        RESULTS.fetch_or(WAITER_OK, Relaxed);
    }
}

#[cfg(feature = "m10-shared-i2c")]
fn validate_i2c(clocks: Clocks) -> Result<()> {
    use super::SharedI2c;

    // SAFETY: The separate I2C profile requires verified external pull-ups
    // and idle lines. SPI2 remains open to exercise independent claims.
    let i2c = unsafe { SharedI2c::open(clocks) }?;
    let result = (|| {
        // Address-only probe and one-byte word address. These do not
        // program EEPROM data.
        i2c.write_read(0x50, &[], &mut [], TIMEOUT)?;
        i2c.write_read(0x50, &[0], &mut [], TIMEOUT)?;
        let mut expected = [0; 32];
        let mut other = [0; 32];
        i2c.write_read(0x50, &[0], &mut expected, TIMEOUT)?;
        for n in [1, 2, 3, 32] {
            i2c.write_read(0x50, &[0], &mut other[..n], TIMEOUT)?;
            ensure(other[..n] == expected[..n])?;
        }
        Ok(())
    })();
    result.and(i2c.close())
}

fn ensure(valid: bool) -> Result<()> {
    valid.then_some(()).ok_or(Error::Io)
}
