# M11 touch calibration

`Calibration` maps raw points to native panel pixels using three
raw-target pairs. `Calibration::from_points` constructs a mapping and
`set_points` replaces an existing mapping only after the new input
validates. `is_valid` indicates whether a mapping is available, and
`reset` clears the RAM state. The coordinates and dimensions are `u16`.
The implementation keeps coefficients as exact integer ratios in `i64`
and rounds each coordinate once. It rejects empty dimensions, out-of-range
targets, and collinear or duplicated points in either coordinate space.

`map` clips native output to the panel and applies the current display
orientation. `error_at` returns absolute x and y error in the native
orientation using the rounded, unclipped result. Keep holdout targets
separate from the points used for the fit so errors at the edges remain
visible. A controller that already emits pixel coordinates can use
`AxisTransform` to swap axes, clip, invert axes and apply orientation.
This mapping requires confirmation of the controller's coordinate units
and range.

## Five-target session

`CalibrationSession::new` accepts native dimensions and the per-axis
error limit. `step` supplies the initial target. `observe` accepts filtered
samples and advances the session only on a valid contact or its explicit
release. The upper-left, upper-right and lower-left points establish the
fit. The lower-right and center points check the error. `Passed` installs
the mapping and reports both holdout errors. `Rejected` reports the errors
and preserves the existing mapping. `InvalidFit` also preserves it.

## Bench procedure once the physical touch binding is enabled

1. Set the display to its native orientation. Display each session target,
   which is inset from the physical edge, as the session requests it.
2. Collect five raw samples within a bounded deadline for each stable
   press. Filter the group using limits derived from the installed
   controller and pass the result to `observe`. Retry invalid groups
   within the operator timeout. Advance after a confirmed release.
3. Record the final session result and absolute x and y holdout errors.
   Confirm the panel's agreed acceptance limit matches the session's
   configured limit before relying on the mapping.
4. Check center and edge contacts in all four display orientations. Draw
   each mapped point at the reported contact location. Record raw points,
   expected coordinates, errors, orientation and outcome over USART1.
5. Check calibration reset and confirm the normal input path waits for a
   valid mapping before emitting coordinates. RAM calibration needs to be
   rerun after reboot.

The current firmware exercises calibration with synthetic samples. The
interactive targets, physical accuracy and module-specific filter settings
still require a verified touch source. Record the measurements in the
[M11 hardware worksheet](../validation/M11-hardware-template.md).
