// SPDX-License-Identifier: Apache-2.0
//! Opt-in raw touch input check with bounded operator time.

use super::{
    device_validation::{Driver, MODEL},
    metrics, runtime,
};
use crate::m2::ticks;
use anova_board::{
    touch_probe::{REQUESTS, TouchProbe},
    usart::Usart1,
};
use anova_device::{
    Access, Device, DeviceCapabilities, DeviceClass, DeviceError, DeviceInfo, DeviceName, Result,
    touch::{RawTouchPoint, TouchSample},
};
use core::fmt::Write;

const CAPTURE_TICKS: u32 = 30_000;
const POLL_TICKS: u32 = 20;
const TRANSFER_TICKS: u32 = 5;

#[derive(Default)]
struct Capture {
    first: Option<RawTouchPoint>,
    last: Option<RawTouchPoint>,
    samples: u32,
    released: bool,
}

pub(super) struct Probe {
    hclk_hz: u32,
    capture: Capture,
}

impl Device for Probe {
    fn init(&mut self) -> Result<()> {
        // SAFETY: The registry has claimed REQUESTS. The opt-in firmware
        // runs on the confirmed module and board routes before other work.
        let mut controller = unsafe { TouchProbe::acquire(self.hclk_hz, ticks, metrics::stamp)? };
        controller.arm(ticks().wrapping_add(TRANSFER_TICKS))?;
        let started = ticks();
        while ticks().wrapping_sub(started) < CAPTURE_TICKS {
            match controller.sample(ticks().wrapping_add(TRANSFER_TICKS))? {
                TouchSample::Contact(sample) => {
                    self.capture.first.get_or_insert(sample.point);
                    self.capture.last = Some(sample.point);
                    self.capture.samples += 1;
                }
                TouchSample::Released if self.capture.samples != 0 => {
                    self.capture.released = true;
                    break;
                }
                TouchSample::Released | TouchSample::Invalid => {}
            }
            runtime::sleep_ticks(POLL_TICKS).map_err(|_| DeviceError::Io)?;
        }
        Ok(())
    }

    fn deinit(&mut self) -> Result<()> {
        Ok(())
    }
}

fn capture(hclk_hz: u32) -> Result<Capture> {
    let info = DeviceInfo {
        name: DeviceName::new("touch-probe")?,
        class: DeviceClass::Input,
        capabilities: DeviceCapabilities::NONE,
    };
    let baseline = MODEL.0.with(|table| table.resource_usage())?;
    let probe = Probe {
        hclk_hz,
        capture: Capture::default(),
    };
    let id = MODEL
        .0
        .with(|table| table.register(info, Driver::TouchProbe(probe), REQUESTS))??;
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
        Driver::TouchProbe(probe) => Ok(probe.capture),
        _ => Err(DeviceError::InvalidState),
    }
}

pub(super) fn report(uart: &mut Option<Usart1>, hclk_hz: u32) {
    if let Some(uart) = uart.as_mut() {
        let _ = writeln!(
            uart,
            "[M11] TOUCH RAW READY press, drag and release within 30 seconds\r"
        );
    }
    let result = capture(hclk_hz);
    if let Some(uart) = uart.as_mut() {
        match result {
            Ok(capture) => {
                let status =
                    if capture.samples >= 2 && capture.released && capture.first != capture.last {
                        "PASS"
                    } else {
                        "PENDING"
                    };
                let _ = writeln!(
                    uart,
                    "[M11] TOUCH RAW {status} samples={} first={:?} last={:?} released={}\r",
                    capture.samples, capture.first, capture.last, capture.released
                );
            }
            Err(error) => {
                let _ = writeln!(uart, "[M11] TOUCH RAW FAIL {error:?}\r");
            }
        }
    }
}
