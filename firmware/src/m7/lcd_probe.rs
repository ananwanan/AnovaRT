// SPDX-License-Identifier: Apache-2.0
//! Opt-in identification of the V6 LCD module, without drawing or backlight.

use super::device_validation::{Driver, MODEL};
use anova_board::{
    lcd_probe::{self, ProbeIds},
    usart::Usart1,
};
use anova_device::{
    Access, Device, DeviceCapabilities, DeviceClass, DeviceError, DeviceInfo, DeviceName, Result,
};
use core::fmt::Write;

pub(super) enum Probe {
    Identify(Option<ProbeIds>),
    #[cfg(feature = "m11-lcd-demo")]
    Demo(Option<Usart1>),
}

impl Device for Probe {
    fn init(&mut self) -> Result<()> {
        match self {
            Self::Identify(ids) => {
                // SAFETY: The registry claims REQUESTS before init. The
                // opt-in probe runs before other board GPIO writers.
                *ids = Some(unsafe { lcd_probe::read_ids()? });
                Ok(())
            }
            #[cfg(feature = "m11-lcd-demo")]
            // SAFETY: The demo is registered with DISPLAY_REQUESTS.
            Self::Demo(uart) => unsafe { demo::draw(uart) },
        }
    }

    fn deinit(&mut self) -> Result<()> {
        // The BSP restores the bus before returning from read_ids.
        Ok(())
    }
}

fn identify() -> Result<ProbeIds> {
    let info = DeviceInfo {
        name: DeviceName::new("lcd-probe")?,
        class: DeviceClass::Display,
        capabilities: DeviceCapabilities::NONE,
    };
    let baseline = MODEL.0.with(|table| table.resource_usage())?;
    let id = MODEL.0.with(|table| {
        table.register(
            info,
            Driver::LcdProbe(Probe::Identify(None)),
            lcd_probe::REQUESTS,
        )
    })??;
    let initialized = MODEL.init(id);
    if initialized.is_ok() {
        MODEL.deinit(id)?;
    }
    let driver = MODEL.0.with(|table| table.unregister(id))??;
    if MODEL.0.with(|table| table.resource_usage())? != baseline {
        return Err(DeviceError::Faulted);
    }
    initialized?;
    match driver {
        Driver::LcdProbe(Probe::Identify(Some(ids))) => Ok(ids),
        _ => Err(DeviceError::InvalidState),
    }
}

fn stable_id(reads: [[u16; 4]; 2], expected: [u8; 3]) -> bool {
    reads
        .iter()
        .all(|&[_, first, second, third]| [first as u8, second as u8, third as u8] == expected)
}

pub(super) fn report(uart: &mut Option<Usart1>) {
    let result = super::runtime::sleep_ticks(120)
        .map_err(|_| DeviceError::Io)
        .and_then(|()| identify());
    if let Some(uart) = uart {
        match result {
            Ok(ids) => {
                let controller = if stable_id(ids.display_identification, [0x85, 0x85, 0x52]) {
                    "ST7789V"
                } else if ids
                    .read_id4
                    .is_some_and(|reads| stable_id(reads, [0x00, 0x93, 0x41]))
                {
                    "ILI9341"
                } else {
                    "unresolved"
                };
                let _ = writeln!(
                    uart,
                    "[M11] LCD RDDID(04)={:04X?} ID4(D3)={:04X?} RDDPM(0A)={:04X?}\r",
                    ids.display_identification, ids.read_id4, ids.power_mode
                );
                let _ = writeln!(uart, "[M11] LCD ID READ controller={controller}\r");
            }
            Err(error) => {
                let _ = writeln!(uart, "[M11] LCD ID FAIL {error:?}\r");
            }
        }
    }
}

#[cfg(feature = "m11-lcd-demo")]
#[path = "lcd_demo.rs"]
pub(super) mod demo;
