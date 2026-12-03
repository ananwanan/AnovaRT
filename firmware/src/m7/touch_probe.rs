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
    pen_low_before_arm: bool,
    pen_low_after_arm: bool,
    idle_polls: u32,
    invalid_polls: u32,
    timed_polls: u32,
    min_cycles: u32,
    max_cycles: u32,
    total_cycles: u64,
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
        self.capture.pen_low_before_arm = controller.pen_pressed();
        controller.arm(ticks().wrapping_add(TRANSFER_TICKS))?;
        self.capture.pen_low_after_arm = controller.pen_pressed();
        let started = ticks();
        while ticks().wrapping_sub(started) < CAPTURE_TICKS {
            let started_cycles = metrics::cycle_time();
            let sample = controller.sample(ticks().wrapping_add(TRANSFER_TICKS))?;
            let elapsed_cycles = metrics::cycle_time().wrapping_sub(started_cycles);
            match sample {
                TouchSample::Contact(sample) => {
                    self.capture.first.get_or_insert(sample.point);
                    self.capture.last = Some(sample.point);
                    self.capture.samples += 1;
                    self.capture.min_cycles = if self.capture.timed_polls == 0 {
                        elapsed_cycles
                    } else {
                        self.capture.min_cycles.min(elapsed_cycles)
                    };
                    self.capture.max_cycles = self.capture.max_cycles.max(elapsed_cycles);
                    self.capture.total_cycles += u64::from(elapsed_cycles);
                    self.capture.timed_polls += 1;
                }
                TouchSample::Released if self.capture.samples != 0 => {
                    self.capture.released = true;
                    break;
                }
                TouchSample::Released => self.capture.idle_polls += 1,
                TouchSample::Invalid => self.capture.invalid_polls += 1,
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
                let _ = writeln!(
                    uart,
                    "[M11] TOUCH PEN low_before_arm={} low_after_arm={} idle_polls={} invalid_polls={} interval_ticks={}\r",
                    capture.pen_low_before_arm,
                    capture.pen_low_after_arm,
                    capture.idle_polls,
                    capture.invalid_polls,
                    POLL_TICKS,
                );
                if capture.timed_polls != 0 {
                    let _ = writeln!(
                        uart,
                        "[M11] TOUCH CONTACT SAMPLE cycles_min={} mean={} max={} samples={}\r",
                        capture.min_cycles,
                        capture.total_cycles / u64::from(capture.timed_polls),
                        capture.max_cycles,
                        capture.timed_polls,
                    );
                }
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
