// SPDX-License-Identifier: Apache-2.0

use super::{RawTouchPoint, TouchPoint, TouchSample};
use crate::{
    DeviceError, Result,
    display::{Dimensions, Orientation},
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AxisTransform {
    pub swap_xy: bool,
    pub invert_x: bool,
    pub invert_y: bool,
}

impl AxisTransform {
    /// Use when the controller already reports coordinates in panel pixel units.
    /// Swap first, clip to native dimensions, then invert and rotate.
    pub fn map(
        self,
        raw: RawTouchPoint,
        native: Dimensions,
        orientation: Orientation,
    ) -> Result<TouchPoint> {
        validate_dimensions(native)?;
        let (x, y) = if self.swap_xy {
            (raw.y, raw.x)
        } else {
            (raw.x, raw.y)
        };
        let x = transform_axis(x, native.width - 1, self.invert_x);
        let y = transform_axis(y, native.height - 1, self.invert_y);
        orient(native, orientation, x, y)
    }
}

fn transform_axis(value: u16, max: u16, invert: bool) -> u16 {
    let value = value.min(max);
    if invert { max - value } else { value }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CalibrationPoint {
    pub raw: RawTouchPoint,
    pub screen: TouchPoint,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CoordinateError {
    pub x: u64,
    pub y: u64,
}

struct Affine {
    x: [i64; 3],
    y: [i64; 3],
    denominator: i64,
}

impl Affine {
    fn transform(&self, raw: RawTouchPoint) -> (i64, i64) {
        let evaluate = |[a, b, c]: [i64; 3]| {
            let numerator = a * i64::from(raw.x) + b * i64::from(raw.y) + c;
            let half = self.denominator / 2;
            (numerator + if numerator < 0 { -half } else { half }) / self.denominator
        };
        (evaluate(self.x), evaluate(self.y))
    }
}

/// Three-point affine mapping into the display's native orientation.
/// The coefficients are exact integer ratios and mapped pixels round once.
pub struct Calibration {
    native: Dimensions,
    affine: Option<Affine>,
}

impl Calibration {
    pub fn new(native: Dimensions) -> Result<Self> {
        validate_dimensions(native)?;
        Ok(Self {
            native,
            affine: None,
        })
    }

    pub fn from_points(native: Dimensions, points: [CalibrationPoint; 3]) -> Result<Self> {
        let mut calibration = Self::new(native)?;
        calibration.set_points(points)?;
        Ok(calibration)
    }

    /// Use widely separated targets. Invalid input preserves the current mapping.
    pub fn set_points(&mut self, points: [CalibrationPoint; 3]) -> Result<()> {
        if points
            .iter()
            .any(|p| p.screen.x >= self.native.width || p.screen.y >= self.native.height)
        {
            return Err(DeviceError::InvalidArgument);
        }
        let [a, b, c] = points;
        let raw_b = (difference(b.raw.x, a.raw.x), difference(b.raw.y, a.raw.y));
        let raw_c = (difference(c.raw.x, a.raw.x), difference(c.raw.y, a.raw.y));
        let screen_b = (
            difference(b.screen.x, a.screen.x),
            difference(b.screen.y, a.screen.y),
        );
        let screen_c = (
            difference(c.screen.x, a.screen.x),
            difference(c.screen.y, a.screen.y),
        );
        let determinant = cross(raw_b, raw_c);
        if determinant == 0 || cross(screen_b, screen_c) == 0 {
            return Err(DeviceError::InvalidArgument);
        }

        // All input and output coordinates are u16. Differences fit 16 magnitude
        // bits, cross products and slope numerators fit 33, and the full
        // evaluated numerator including the constant fits fewer than 52 bits.
        let sign = determinant.signum();
        let denominator = determinant.abs();
        let axis = |origin, delta_b, delta_c| {
            let x = cross((delta_b, delta_c), (raw_b.1, raw_c.1)) * sign;
            let y = cross((raw_b.0, raw_c.0), (delta_b, delta_c)) * sign;
            let offset =
                i64::from(origin) * denominator - x * i64::from(a.raw.x) - y * i64::from(a.raw.y);
            [x, y, offset]
        };
        self.affine = Some(Affine {
            x: axis(a.screen.x, screen_b.0, screen_c.0),
            y: axis(a.screen.y, screen_b.1, screen_c.1),
            denominator,
        });
        Ok(())
    }

    pub fn is_valid(&self) -> bool {
        self.affine.is_some()
    }

    pub fn reset(&mut self) {
        self.affine = None;
    }

    pub fn map(&self, raw: RawTouchPoint, orientation: Orientation) -> Result<TouchPoint> {
        let (x, y) = self.evaluate(raw)?;
        orient(
            self.native,
            orientation,
            x.clamp(0, i64::from(self.native.width - 1)) as u16,
            y.clamp(0, i64::from(self.native.height - 1)) as u16,
        )
    }

    /// Measure the absolute per-axis pixel error before clipping. Use targets
    /// held out of the fit to check calibration quality.
    pub fn error_at(
        &self,
        raw: RawTouchPoint,
        expected_native: TouchPoint,
    ) -> Result<CoordinateError> {
        if expected_native.x >= self.native.width || expected_native.y >= self.native.height {
            return Err(DeviceError::InvalidArgument);
        }
        let (x, y) = self.evaluate(raw)?;
        Ok(CoordinateError {
            x: x.abs_diff(i64::from(expected_native.x)),
            y: y.abs_diff(i64::from(expected_native.y)),
        })
    }

    fn evaluate(&self, raw: RawTouchPoint) -> Result<(i64, i64)> {
        self.affine
            .as_ref()
            .map(|affine| affine.transform(raw))
            .ok_or(DeviceError::NotInitialized)
    }
}

const FIT_TARGETS: usize = 3;
const CHECK_TARGETS: usize = 2;
const TARGETS: usize = FIT_TARGETS + CHECK_TARGETS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CalibrationStep {
    AwaitContact(TouchPoint),
    AwaitRelease(TouchPoint),
    Passed([CoordinateError; CHECK_TARGETS]),
    Rejected([CoordinateError; CHECK_TARGETS]),
    InvalidFit,
}

/// Five-target interactive calibration with no hardware waits. Display the
/// reported target in native coordinates and feed filtered samples. The three
/// fit marks establish the affine mapping. Two other marks check the error.
pub struct CalibrationSession {
    native: Dimensions,
    targets: [TouchPoint; TARGETS],
    samples: [RawTouchPoint; TARGETS],
    index: usize,
    max_pixel_error: u16,
    step: CalibrationStep,
}

impl CalibrationSession {
    pub fn new(native: Dimensions, max_pixel_error: u16) -> Result<Self> {
        if native.width < 3 || native.height < 3 {
            return Err(DeviceError::InvalidArgument);
        }
        let max_x = native.width - 1;
        let max_y = native.height - 1;
        let left = max_x / 8;
        let top = max_y / 8;
        let right = max_x - left;
        let bottom = max_y - top;
        let targets = [
            TouchPoint { x: left, y: top },
            TouchPoint { x: right, y: top },
            TouchPoint { x: left, y: bottom },
            TouchPoint {
                x: right,
                y: bottom,
            },
            TouchPoint {
                x: max_x / 2,
                y: max_y / 2,
            },
        ];
        Ok(Self {
            native,
            targets,
            samples: [RawTouchPoint { x: 0, y: 0 }; TARGETS],
            index: 0,
            max_pixel_error,
            step: CalibrationStep::AwaitContact(targets[0]),
        })
    }

    pub fn step(&self) -> CalibrationStep {
        self.step
    }

    /// Require an explicit release between accepted targets. Install the result
    /// only after the two held-out targets meet the per-axis error bound.
    pub fn observe(
        &mut self,
        sample: TouchSample,
        calibration: &mut Calibration,
    ) -> Result<CalibrationStep> {
        if self.native != calibration.native {
            return Err(DeviceError::InvalidArgument);
        }
        match (self.step, sample) {
            (CalibrationStep::AwaitContact(target), TouchSample::Contact(sample)) => {
                self.samples[self.index] = sample.point;
                self.step = CalibrationStep::AwaitRelease(target);
            }
            (CalibrationStep::AwaitRelease(_), TouchSample::Released) => {
                let next = self.index + 1;
                self.step = if next < TARGETS {
                    CalibrationStep::AwaitContact(self.targets[next])
                } else {
                    self.validate(calibration)?
                };
                self.index = next;
            }
            _ => {}
        }
        Ok(self.step)
    }

    fn validate(&self, calibration: &mut Calibration) -> Result<CalibrationStep> {
        let points = core::array::from_fn(|i| CalibrationPoint {
            screen: self.targets[i],
            raw: self.samples[i],
        });
        let Ok(candidate) = Calibration::from_points(self.native, points) else {
            return Ok(CalibrationStep::InvalidFit);
        };
        let mut errors = [CoordinateError { x: 0, y: 0 }; CHECK_TARGETS];
        for (i, error) in errors.iter_mut().enumerate() {
            let i = i + FIT_TARGETS;
            *error = candidate.error_at(self.samples[i], self.targets[i])?;
        }
        let limit = u64::from(self.max_pixel_error);
        if errors
            .iter()
            .any(|error| error.x > limit || error.y > limit)
        {
            return Ok(CalibrationStep::Rejected(errors));
        }
        *calibration = candidate;
        Ok(CalibrationStep::Passed(errors))
    }
}

fn validate_dimensions(native: Dimensions) -> Result<()> {
    if native.width == 0 || native.height == 0 {
        return Err(DeviceError::InvalidArgument);
    }
    Ok(())
}

fn orient(native: Dimensions, orientation: Orientation, x: u16, y: u16) -> Result<TouchPoint> {
    let (x, y) = orientation.from_native(native, x, y)?;
    Ok(TouchPoint { x, y })
}

fn difference(a: u16, b: u16) -> i64 {
    i64::from(a) - i64::from(b)
}

fn cross((a, b): (i64, i64), (c, d): (i64, i64)) -> i64 {
    a * d - b * c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch::RawTouchSample;

    const NATIVE: Dimensions = Dimensions {
        width: 240,
        height: 320,
    };

    fn point(raw_x: u16, raw_y: u16, x: u16, y: u16) -> CalibrationPoint {
        CalibrationPoint {
            raw: RawTouchPoint { x: raw_x, y: raw_y },
            screen: TouchPoint { x, y },
        }
    }

    #[test]
    fn identity_and_all_display_orientations() {
        let cal = Calibration::from_points(
            NATIVE,
            [
                point(0, 0, 0, 0),
                point(120, 0, 120, 0),
                point(0, 150, 0, 150),
            ],
        )
        .unwrap();
        let raw = RawTouchPoint { x: 10, y: 20 };
        for (orientation, expected) in [
            (Orientation::Deg0, TouchPoint { x: 10, y: 20 }),
            (Orientation::Deg90, TouchPoint { x: 20, y: 229 }),
            (Orientation::Deg180, TouchPoint { x: 229, y: 299 }),
            (Orientation::Deg270, TouchPoint { x: 299, y: 10 }),
        ] {
            assert_eq!(cal.map(raw, orientation), Ok(expected));
        }
    }

    #[test]
    fn affine_scale_offsets_inversion_swap_and_clipping() {
        let cal = Calibration::from_points(
            NATIVE,
            [
                point(100, 200, 180, 20),
                point(500, 200, 180, 220),
                point(100, 400, 80, 20),
            ],
        )
        .unwrap();
        assert_eq!(
            cal.map(RawTouchPoint { x: 201, y: 221 }, Orientation::Deg0),
            Ok(TouchPoint { x: 170, y: 71 })
        );
        assert_eq!(
            cal.map(RawTouchPoint { x: 0, y: 700 }, Orientation::Deg0),
            Ok(TouchPoint { x: 0, y: 0 })
        );
        assert_eq!(
            cal.error_at(RawTouchPoint { x: 0, y: 700 }, TouchPoint { x: 0, y: 0 }),
            Ok(CoordinateError { x: 70, y: 30 })
        );
        let axes = AxisTransform {
            swap_xy: true,
            invert_x: true,
            invert_y: true,
        };
        assert_eq!(
            axes.map(RawTouchPoint { x: 20, y: 900 }, NATIVE, Orientation::Deg90),
            Ok(TouchPoint { x: 299, y: 239 })
        );
    }

    #[test]
    fn rejects_collinear_duplicate_and_out_of_range_fit_and_can_reset() {
        let mut cal = Calibration::new(NATIVE).unwrap();
        let raw = RawTouchPoint { x: 1, y: 2 };
        assert_eq!(
            cal.map(raw, Orientation::Deg0),
            Err(DeviceError::NotInitialized)
        );
        let good = [point(0, 0, 0, 0), point(1, 0, 1, 0), point(0, 2, 0, 2)];
        cal.set_points(good).unwrap();
        for bad in [
            [good[0], good[1], point(2, 0, 0, 2)],
            [good[0], good[1], point(1, 0, 0, 2)],
            [good[0], good[1], point(0, 2, 2, 0)],
            [good[0], good[1], point(0, 2, NATIVE.width, 2)],
        ] {
            assert_eq!(cal.set_points(bad), Err(DeviceError::InvalidArgument));
            assert!(cal.is_valid());
            assert_eq!(
                cal.map(raw, Orientation::Deg0),
                Ok(TouchPoint { x: 1, y: 2 })
            );
        }
        cal.reset();
        assert!(!cal.is_valid());
        assert_eq!(
            cal.map(raw, Orientation::Deg0),
            Err(DeviceError::NotInitialized)
        );
    }

    #[test]
    fn wide_arithmetic_handles_extreme_input_and_small_nonzero_determinant() {
        let max = u16::MAX;
        let native = Dimensions {
            width: max,
            height: max,
        };
        let cal = Calibration::from_points(
            native,
            [
                point(0, 0, 1, 1),
                point(max, max - 1, max - 1, 1),
                point(max - 1, max - 2, 1, max - 1),
            ],
        )
        .unwrap();
        let raw = RawTouchPoint { x: max, y: 0 };
        let clipped = TouchPoint { x: 0, y: max - 1 };
        assert_eq!(cal.map(raw, Orientation::Deg0), Ok(clipped));
        let error = cal.error_at(raw, clipped).unwrap();
        assert!(error.x > u64::from(u32::MAX));
        assert!(error.y > u64::from(u32::MAX));
    }

    fn sample(x: u16, y: u16) -> TouchSample {
        TouchSample::Contact(RawTouchSample {
            point: RawTouchPoint { x, y },
            pressure: None,
        })
    }

    #[test]
    fn interactive_session_requires_release_and_validates_held_out_targets() {
        let mut cal = Calibration::new(NATIVE).unwrap();
        let mut session = CalibrationSession::new(NATIVE, 2).unwrap();
        for index in 0..TARGETS {
            let CalibrationStep::AwaitContact(target) = session.step() else {
                panic!()
            };
            let x = target.x * 2 + 100 + if index == FIT_TARGETS { 4 } else { 0 };
            let y = target.y * 2 + 200;
            let held = CalibrationStep::AwaitRelease(target);
            assert_eq!(session.observe(sample(x, y), &mut cal), Ok(held));
            assert_eq!(session.observe(sample(0, 0), &mut cal), Ok(held));
            assert_eq!(session.observe(TouchSample::Invalid, &mut cal), Ok(held));
            assert!(!cal.is_valid());
            session.observe(TouchSample::Released, &mut cal).unwrap();
        }
        assert_eq!(
            session.step(),
            CalibrationStep::Passed([
                CoordinateError { x: 2, y: 0 },
                CoordinateError { x: 0, y: 0 },
            ])
        );
        assert_eq!(
            cal.map(RawTouchPoint { x: 140, y: 260 }, Orientation::Deg0),
            Ok(TouchPoint { x: 20, y: 30 })
        );
    }

    #[test]
    fn failed_session_preserves_previous_calibration() {
        let mut cal = Calibration::from_points(
            NATIVE,
            [point(0, 0, 0, 0), point(10, 0, 20, 0), point(0, 15, 0, 30)],
        )
        .unwrap();
        for singular in [false, true] {
            let mut session = CalibrationSession::new(NATIVE, 2).unwrap();
            for index in 0..TARGETS {
                let CalibrationStep::AwaitContact(target) = session.step() else {
                    panic!()
                };
                let raw = if singular {
                    sample(0, 0)
                } else if index == FIT_TARGETS {
                    sample(target.x + 3, target.y)
                } else {
                    sample(target.x, target.y)
                };
                session.observe(raw, &mut cal).unwrap();
                session.observe(TouchSample::Released, &mut cal).unwrap();
            }
            let expected = if singular {
                CalibrationStep::InvalidFit
            } else {
                CalibrationStep::Rejected([
                    CoordinateError { x: 3, y: 0 },
                    CoordinateError { x: 0, y: 0 },
                ])
            };
            assert_eq!(session.step(), expected);
            assert_eq!(
                cal.map(RawTouchPoint { x: 5, y: 10 }, Orientation::Deg0),
                Ok(TouchPoint { x: 10, y: 20 })
            );
        }
    }
}
