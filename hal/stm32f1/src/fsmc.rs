// SPDX-License-Identifier: Apache-2.0
//! Bounded, polled register reads on STM32F103 FSMC NE4.

use anova_cortex_m::interrupt::{critical_section, dsb};

use crate::{
    gpio::{Mode, Pin, SavedPin, Speed},
    mmio,
};

pub const NE4_START: usize = 0x6c00_0000;
pub const NE4_LENGTH: usize = 0x0400_0000;
pub const NE4_REGISTERS: usize = 0xa000_0018;
pub const NE4_REGISTERS_LENGTH: usize = 8;

const BCR4: usize = NE4_REGISTERS;
const BTR4: usize = NE4_REGISTERS + 4;
const AHBENR: usize = 0x4002_1014;
const FSMCEN: u32 = 1 << 8;
const MBKEN: u32 = 1;
const WREN: u32 = 1 << 12;
const RESERVED_BCR_BIT: u32 = 1 << 7;
const MWID_16: u32 = 1 << 4;

// RM0008 Mode 1: nonmultiplexed SRAM timing, no burst or external wait.
// At HCLK <= 72 MHz, ADDSET=15 gives >=222 ns of setup and DATAST=63
// gives >=888 ns in either data phase. ADDHLD and CLKDIV use valid
// encodings even though Mode 1 ignores them. No BWTR register is used.
const CONTROL: u32 = WREN | RESERVED_BCR_BIT | MWID_16;
const TIMING: u32 = (1 << 20) | (15 << 16) | (63 << 8) | (1 << 4) | 15;
const SELECT_IDLE: Mode = Mode::PushPull(Speed::Mhz10, true);
const SELECT_FSMC: Mode = Mode::AlternatePushPull(Speed::Mhz10, true);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidAddressLine,
    Busy,
}

struct Clock {
    was_enabled: bool,
}

impl Clock {
    fn enable() -> Self {
        critical_section(|| {
            // SAFETY: RCC AHBENR is aligned. The scope owns the FSMC gate and
            // the critical section protects this RMW from other gate users.
            let current = unsafe { mmio::read(AHBENR) };
            if current & FSMCEN == 0 {
                // SAFETY: Change only FSMCEN and wait for the gate write to post.
                unsafe {
                    mmio::write(AHBENR, current | FSMCEN);
                    let _ = mmio::read(AHBENR);
                }
            }
            Self {
                was_enabled: current & FSMCEN != 0,
            }
        })
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        if !self.was_enabled {
            critical_section(|| {
                // SAFETY: The scope restored the disabled bank and still
                // owns the clock gate. Preserve other AHB gate updates.
                unsafe {
                    mmio::write(AHBENR, mmio::read(AHBENR) & !FSMCEN);
                    let _ = mmio::read(AHBENR);
                }
            });
        }
    }
}

struct Bank {
    control: u32,
    timing: u32,
}

impl Drop for Bank {
    fn drop(&mut self) {
        // SAFETY: The bank remains clocked and exclusively owned. The saved
        // control value has MBKEN clear, so restore timing with the bank off.
        unsafe {
            mmio::write(BCR4, self.control);
            mmio::write(BTR4, self.timing);
        }
        dsb();
    }
}

/// Temporary NE4 halfword command and data ports.
pub struct RegisterReads {
    data: usize,
}

impl RegisterReads {
    /// Write one command or data halfword using the configured asynchronous bank.
    pub fn write(&mut self, command: bool, value: u16) {
        let address = if command { NE4_START } else { self.data };
        // SAFETY: This handle is only available while the mapped bank is owned.
        unsafe { core::ptr::write_volatile(core::ptr::without_provenance_mut(address), value) };
    }

    /// Send one command byte and read the requested number of raw halfwords.
    /// FSMC generates one external cycle per halfword.
    pub fn read<const N: usize>(&mut self, command: u8) -> [u16; N] {
        idle_gap();
        // SAFETY: The bus scope owns both mapped locations, and configures
        // the 16-bit asynchronous bank before making this handle available.
        unsafe {
            core::ptr::write_volatile(
                core::ptr::without_provenance_mut(NE4_START),
                u16::from(command),
            );
            dsb();
            core::array::from_fn(|_| {
                idle_gap();
                core::ptr::read_volatile(core::ptr::without_provenance(self.data))
            })
        }
    }
}

fn idle_gap() {
    // Mode 1 fixes the turnaround for some read/write combinations to
    // one HCLK. Allow another 16 instruction cycles (>=222 ns at 72 MHz).
    // SAFETY: These instructions only consume time. The default memory
    // clobber preserves their ordering relative to the volatile accesses.
    unsafe {
        core::arch::asm!(
            ".rept 16",
            "nop",
            ".endr",
            options(nostack, preserves_flags)
        );
    }
}

/// Run a register-read operation on a temporarily configured NE4 route.
/// Only the provided pins and this bank's registers are changed. Pin modes,
/// pin latches, bank configuration and the FSMC gate are restored on return.
///
/// # Safety
/// Own the FSMC gate, bank registers, mapped window and all given GPIOs with
/// compatible port clock claims. Confirm a powered 16-bit 8080 device with
/// active-low NE4, nonmultiplexed signals, and a low-command/high-data
/// select on the supplied address line. `signals` contains every data and
/// control pad except NE4, and all pins must be distinct and free of
/// GPIO configuration locks. HCLK must remain at or below 72 MHz and
/// all callers must respect the docked device's supported commands.
pub unsafe fn with_ne4<T, const N: usize>(
    signals: [Pin; N],
    select: Pin,
    address_line: u8,
    read: impl FnOnce(&mut RegisterReads) -> T,
) -> Result<T, Error> {
    if address_line >= 25 {
        return Err(Error::InvalidAddressLine);
    }
    // A0 is HADDR bit 1 in 16-bit mode (RM0008, bank address mapping).
    let data = NE4_START + (2 << address_line);
    let _clock = Clock::enable();
    // SAFETY: The aligned register is clocked and claimed for this scope.
    let control = unsafe { mmio::read(BCR4) };
    if control & MBKEN != 0 {
        return Err(Error::Busy);
    }
    // SAFETY: The caller owns and verified the select and signal GPIOs.
    let mut select = unsafe { SavedPin::capture(select) };
    // SAFETY: Inactive select isolates the device during the pin handoff.
    unsafe { select.configure(SELECT_IDLE) };
    let signals = signals.map(|pin| {
        // SAFETY: Each distinct pin is claimed and approved for FSMC.
        unsafe {
            let mut saved = SavedPin::capture(pin);
            saved.configure(Mode::AlternatePushPull(Speed::Mhz10, false));
            saved
        }
    });
    // SAFETY: The bank is disabled and the caller owns its aligned
    // registers. Configure a finite 16-bit asynchronous bus before driving
    // NE4 from its alternate function.
    let bank = unsafe {
        let timing = mmio::read(BTR4);
        mmio::write(BTR4, TIMING);
        mmio::write(BCR4, CONTROL | MBKEN);
        dsb();
        select.configure(SELECT_FSMC);
        Bank { control, timing }
    };
    let result = read(&mut RegisterReads { data });
    dsb();
    // SAFETY: The last access is complete. Drive the select inactive
    // through bank disable and signal restoration.
    unsafe { select.configure(SELECT_IDLE) };
    drop(bank);
    drop(signals);
    drop(select);
    Ok(result)
}
