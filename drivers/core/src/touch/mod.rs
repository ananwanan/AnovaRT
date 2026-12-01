// SPDX-License-Identifier: Apache-2.0
//! Allocation-free touch sampling, coordinate mapping and event preparation.

mod calibration;
mod events;

pub use calibration::{
    AxisTransform, Calibration, CalibrationPoint, CalibrationSession, CalibrationStep,
    CoordinateError,
};
pub use events::{ContactState, EventSink, EventStats, TouchEvent, TouchEventKind, TouchEvents};

use crate::{DeviceError, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawTouchPoint {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TouchPoint {
    pub x: u16,
    pub y: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawTouchSample {
    pub point: RawTouchPoint,
    pub pressure: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TouchSample {
    Released,
    Invalid,
    Contact(RawTouchSample),
}

/// Controller-specific acquisition at an absolute wrapping tick deadline.
/// Call from a worker task with interrupts enabled.
pub trait RawTouchSource {
    fn sample(&mut self, deadline: u32) -> Result<TouchSample>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TouchWait {
    NoWait,
    /// Zero attempts once. The maximum finite wait is `i32::MAX` ticks.
    Ticks(u32),
}

/// Input capability for the event reader. Acquisition and event publication
/// must remain independent of this reader's exclusive device loan.
pub trait TouchDevice {
    fn read_event(&mut self, wait: TouchWait) -> Result<TouchEvent>;
}

pub const SAMPLE_COUNT: usize = 5;
const QUORUM: usize = SAMPLE_COUNT / 2 + 1;

pub struct SampleFilter {
    maximum: RawTouchPoint,
    max_deviation: u16,
    minimum_pressure: Option<u16>,
}

impl SampleFilter {
    pub fn new(
        maximum: RawTouchPoint,
        max_deviation: u16,
        minimum_pressure: Option<u16>,
    ) -> Result<Self> {
        if maximum.x == 0 || maximum.y == 0 {
            return Err(DeviceError::InvalidArgument);
        }
        Ok(Self {
            maximum,
            max_deviation,
            minimum_pressure,
        })
    }

    /// Require a majority of explicit release samples or of inlying contact
    /// samples. Invalid samples never confirm release. Pressure uses the
    /// closest inlier to the filtered coordinates when available.
    pub fn filter(&self, samples: &[TouchSample; SAMPLE_COUNT]) -> TouchSample {
        let mut xs = [0; SAMPLE_COUNT];
        let mut ys = [0; SAMPLE_COUNT];
        let mut accepted = [None; SAMPLE_COUNT];
        let mut count = 0;
        let mut released = 0;
        for sample in samples {
            match *sample {
                TouchSample::Released => released += 1,
                TouchSample::Contact(raw) if self.accepts(raw) => {
                    xs[count] = raw.point.x;
                    ys[count] = raw.point.y;
                    accepted[count] = Some(raw);
                    count += 1;
                }
                _ => {}
            }
        }
        if released >= QUORUM {
            return TouchSample::Released;
        }
        if count < QUORUM {
            return TouchSample::Invalid;
        }

        xs[..count].sort_unstable();
        ys[..count].sort_unstable();
        let point = RawTouchPoint {
            x: xs[count / 2],
            y: ys[count / 2],
        };
        let mut best_pressure = None;
        let mut best_distance = u32::MAX;
        let mut inliers = 0;
        for raw in accepted.into_iter().flatten() {
            let dx = raw.point.x.abs_diff(point.x);
            let dy = raw.point.y.abs_diff(point.y);
            if dx <= self.max_deviation && dy <= self.max_deviation {
                inliers += 1;
                let distance = u32::from(dx) + u32::from(dy);
                if raw.pressure.is_some() && distance < best_distance {
                    best_pressure = raw.pressure;
                    best_distance = distance;
                }
            }
        }
        if inliers >= QUORUM {
            TouchSample::Contact(RawTouchSample {
                point,
                pressure: best_pressure,
            })
        } else {
            TouchSample::Invalid
        }
    }

    fn accepts(&self, sample: RawTouchSample) -> bool {
        sample.point.x <= self.maximum.x
            && sample.point.y <= self.maximum.y
            && self
                .minimum_pressure
                .is_none_or(|minimum| sample.pressure.is_some_and(|p| p >= minimum))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contact(x: u16, y: u16, pressure: Option<u16>) -> TouchSample {
        TouchSample::Contact(RawTouchSample {
            point: RawTouchPoint { x, y },
            pressure,
        })
    }

    #[test]
    fn filter_rejects_outliers_and_uses_contact_quorum() {
        let filter = SampleFilter::new(RawTouchPoint { x: 4095, y: 4095 }, 5, Some(20)).unwrap();
        assert_eq!(
            filter.filter(&[
                contact(100, 202, Some(22)),
                contact(101, 200, Some(24)),
                contact(99, 201, Some(23)),
                contact(4095, 10, Some(20)),
                contact(100, 200, Some(15)),
            ]),
            contact(101, 201, Some(24))
        );
        assert_eq!(
            filter.filter(&[
                contact(50, 50, None),
                contact(4100, 4096, Some(20)),
                contact(10, 10, Some(20)),
                contact(40, 40, Some(20)),
                contact(80, 80, Some(20)),
            ]),
            TouchSample::Invalid
        );
    }

    #[test]
    fn invalid_observations_do_not_confirm_release() {
        let filter = SampleFilter::new(RawTouchPoint { x: 4095, y: 4095 }, 5, None).unwrap();
        assert_eq!(
            filter.filter(&[
                TouchSample::Released,
                TouchSample::Invalid,
                TouchSample::Released,
                TouchSample::Invalid,
                TouchSample::Invalid,
            ]),
            TouchSample::Invalid
        );
        assert_eq!(
            filter.filter(&[
                TouchSample::Released,
                TouchSample::Invalid,
                TouchSample::Released,
                TouchSample::Released,
                contact(100, 100, None),
            ]),
            TouchSample::Released
        );
    }
}
