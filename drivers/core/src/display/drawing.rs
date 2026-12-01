// SPDX-License-Identifier: Apache-2.0
use super::font::{CELL_HEIGHT, CELL_WIDTH, glyph};
use super::{Dimensions, Orientation, Rect, Rgb565};
use crate::{DeviceError, Result};

/// Allocation-free logical display capability.
///
/// Drawing clips to the current dimensions. A shared deadline applies to
/// every transfer in a drawing operation, and a failure can leave a partial
/// drawing. Borrowed pixels are used only for the duration of the call.
pub trait DisplayDevice {
    fn dimensions(&self) -> Dimensions;
    fn orientation(&self) -> Orientation;
    fn set_orientation(&mut self, orientation: Orientation, deadline: u32) -> Result<()>;

    /// Fill the intersection with the logical display. An empty intersection
    /// issues no pixel transfer.
    fn fill_rect(&mut self, rect: Rect, color: Rgb565, deadline: u32) -> Result<()>;

    /// Write row-major pixels to a fully visible rectangle. The pixel count
    /// must match the original region, including for zero-size requests.
    fn write_pixels(&mut self, rect: Rect, pixels: &[Rgb565], deadline: u32) -> Result<()>;

    fn sleep(&mut self, _deadline: u32) -> Result<()> {
        Err(DeviceError::Unsupported)
    }

    fn wake(&mut self, _deadline: u32) -> Result<()> {
        Err(DeviceError::Unsupported)
    }

    fn clear(&mut self, color: Rgb565, deadline: u32) -> Result<()> {
        self.fill_rect(self.dimensions().bounds(), color, deadline)
    }

    fn draw_pixel(&mut self, x: i32, y: i32, color: Rgb565, deadline: u32) -> Result<()> {
        self.fill_rect(Rect::new(x, y, 1, 1), color, deadline)
    }

    /// Draw the visible Bresenham pixels. Starting the interpolation at the
    /// first visible major-axis coordinate preserves the unclipped line phase
    /// and bounds the work even for extreme offscreen endpoints.
    fn draw_line(
        &mut self,
        start: (i32, i32),
        end: (i32, i32),
        color: Rgb565,
        deadline: u32,
    ) -> Result<()> {
        let steep = start.1.abs_diff(end.1) > start.0.abs_diff(end.0);
        let (mut first, mut first_minor) = if steep { (start.1, start.0) } else { start };
        let (mut last, mut last_minor) = if steep { (end.1, end.0) } else { end };
        if first > last {
            core::mem::swap(&mut first, &mut last);
            core::mem::swap(&mut first_minor, &mut last_minor);
        }

        let dimensions = self.dimensions();
        let (major_size, minor_size) = if steep {
            (dimensions.height, dimensions.width)
        } else {
            (dimensions.width, dimensions.height)
        };
        let visible_start = first.max(0);
        let visible_end = last.min(i32::from(major_size) - 1);
        if visible_start > visible_end {
            return Ok(());
        }
        let major_delta = u64::from(first.abs_diff(last));
        let minor_delta = u64::from(first_minor.abs_diff(last_minor));
        let minor_sign = (i64::from(last_minor) - i64::from(first_minor)).signum();
        let divisor = major_delta.max(1);
        let initial_step = u64::from(visible_start.abs_diff(first));
        // Every delta and step fits in u32. Their product plus half a
        // delta fits in u64, even with endpoints at both i32 extremes.
        let initial = minor_delta * initial_step + major_delta / 2;
        let mut offset = initial / divisor;
        let mut error = initial % divisor;
        let mut run = None;
        for major in visible_start..=visible_end {
            let minor = i64::from(first_minor) + minor_sign * offset as i64;
            error += minor_delta;
            if error >= divisor {
                error -= divisor;
                offset += 1;
            }
            if let Some((run_start, run_minor)) = run {
                if minor == i64::from(run_minor) {
                    continue;
                }
                self.fill_rect(
                    line_run(steep, run_start, major - 1, run_minor),
                    color,
                    deadline,
                )?;
                run = None;
            }
            if (0..i64::from(minor_size)).contains(&minor) {
                run = Some((major, minor as i32));
            }
        }
        if let Some((run_start, run_minor)) = run {
            self.fill_rect(
                line_run(steep, run_start, visible_end, run_minor),
                color,
                deadline,
            )?;
        }
        Ok(())
    }

    fn draw_rect(&mut self, rect: Rect, color: Rgb565, deadline: u32) -> Result<()> {
        if rect.clip(self.dimensions()).is_none() {
            return Ok(());
        }
        if rect.width == 1 || rect.height == 1 {
            return self.fill_rect(rect, color, deadline);
        }
        // Intersection with the viewport guarantees x/y are at most u16::MAX.
        let right = rect.x + i32::from(rect.width) - 1;
        let bottom = rect.y + i32::from(rect.height) - 1;
        self.fill_rect(Rect::new(rect.x, rect.y, rect.width, 1), color, deadline)?;
        self.fill_rect(Rect::new(rect.x, bottom, rect.width, 1), color, deadline)?;
        if rect.height > 2 {
            let inner_height = rect.height - 2;
            self.fill_rect(
                Rect::new(rect.x, rect.y + 1, 1, inner_height),
                color,
                deadline,
            )?;
            self.fill_rect(
                Rect::new(right, rect.y + 1, 1, inner_height),
                color,
                deadline,
            )?;
        }
        Ok(())
    }

    /// Draw a row-major bitmap using the original width as the source stride.
    fn draw_bitmap(&mut self, rect: Rect, pixels: &[Rgb565], deadline: u32) -> Result<()> {
        if u32::try_from(pixels.len()) != Ok(rect.pixel_count()) {
            return Err(DeviceError::InvalidArgument);
        }
        let Some(visible) = rect.clip(self.dimensions()) else {
            return Ok(());
        };
        let skip_x = (i32::from(visible.x()) - rect.x) as usize;
        let skip_y = (i32::from(visible.y()) - rect.y) as usize;
        let stride = usize::from(rect.width);
        let start = skip_y * stride + skip_x;
        let count = visible.pixel_count();
        if visible.width() == rect.width {
            // Matching source length and clipping prove this range fits.
            return self.write_pixels(
                visible.rect(),
                &pixels[start..start + count as usize],
                deadline,
            );
        }
        for row in 0..visible.height() {
            let start = start + usize::from(row) * stride;
            let end = start + usize::from(visible.width());
            let line = Rect::new(
                i32::from(visible.x()),
                i32::from(visible.y()) + i32::from(row),
                visible.width(),
                1,
            );
            self.write_pixels(line, &pixels[start..end], deadline)?;
        }
        Ok(())
    }

    fn draw_char(
        &mut self,
        x: i32,
        y: i32,
        ch: char,
        foreground: Rgb565,
        background: Rgb565,
        deadline: u32,
    ) -> Result<()> {
        let rows = u8::try_from(u32::from(ch))
            .ok()
            .and_then(glyph)
            .ok_or(DeviceError::InvalidArgument)?;
        render_glyph(self, (x, y), rows, foreground, background, deadline)
    }

    /// Draw one line of printable ASCII in six-by-seven cells, including
    /// each glyph's trailing background column.
    fn draw_text(
        &mut self,
        x: i32,
        y: i32,
        text: &str,
        foreground: Rgb565,
        background: Rgb565,
        deadline: u32,
    ) -> Result<()> {
        let dimensions = self.dimensions();
        let bytes = text.as_bytes();
        if !bytes.iter().all(|&byte| glyph(byte).is_some()) {
            return Err(DeviceError::InvalidArgument);
        }
        if x >= i32::from(dimensions.width)
            || y >= i32::from(dimensions.height)
            || y <= -i32::from(CELL_HEIGHT)
        {
            return Ok(());
        }
        let advance = i64::from(CELL_WIDTH);
        let offset = i64::from(x);
        let skip = ((-offset).max(0) / advance) as u32;
        let end = ((i64::from(dimensions.width) - offset + advance - 1) / advance) as u32;
        let Ok(start) = usize::try_from(skip) else {
            return Ok(());
        };
        let visible = bytes.iter().enumerate().skip(start);
        for (index, &byte) in visible.take((end - skip) as usize) {
            let xpos = (offset + index as i64 * advance) as i32;
            // The whole string was validated before any operation.
            let rows = glyph(byte).ok_or(DeviceError::InvalidArgument)?;
            render_glyph(self, (xpos, y), rows, foreground, background, deadline)?;
        }
        Ok(())
    }
}

fn line_run(steep: bool, start: i32, end: i32, minor: i32) -> Rect {
    let length = (end - start + 1) as u16;
    if steep {
        Rect::new(minor, start, 1, length)
    } else {
        Rect::new(start, minor, length, 1)
    }
}

fn render_glyph<D: DisplayDevice + ?Sized>(
    display: &mut D,
    (x, y): (i32, i32),
    rows: &[u8; CELL_HEIGHT as usize],
    foreground: Rgb565,
    background: Rgb565,
    deadline: u32,
) -> Result<()> {
    let mut pixels = [background; CELL_WIDTH as usize * CELL_HEIGHT as usize];
    for (row, &bits) in pixels
        .as_chunks_mut::<{ CELL_WIDTH as usize }>()
        .0
        .iter_mut()
        .zip(rows)
    {
        for (column, pixel) in row[..CELL_WIDTH as usize - 1].iter_mut().enumerate() {
            if bits & (1 << (4 - column)) != 0 {
                *pixel = foreground;
            }
        }
    }
    display.draw_bitmap(Rect::new(x, y, CELL_WIDTH, CELL_HEIGHT), &pixels, deadline)
}
