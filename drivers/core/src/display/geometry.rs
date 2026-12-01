// SPDX-License-Identifier: Apache-2.0
use crate::{DeviceError, Result};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dimensions {
    pub width: u16,
    pub height: u16,
}

impl Dimensions {
    pub const fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }

    pub const fn bounds(self) -> Rect {
        Rect::new(0, 0, self.width, self.height)
    }
}

/// A half-open rectangle in logical display coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: u16, height: u16) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn pixel_count(self) -> u32 {
        self.width as u32 * self.height as u32
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (i64::from(self.x) + i64::from(self.width))
            .min(i64::from(other.x) + i64::from(other.width));
        let bottom = (i64::from(self.y) + i64::from(self.height))
            .min(i64::from(other.y) + i64::from(other.height));
        let width = right - i64::from(left);
        let height = bottom - i64::from(top);
        if width <= 0 || height <= 0 {
            return None;
        }
        // Each extent is bounded by the smaller of the two source extents.
        Some(Self::new(left, top, width as u16, height as u16))
    }

    pub fn clip(self, dimensions: Dimensions) -> Option<Window> {
        self.intersection(dimensions.bounds()).map(|rect| Window {
            x: rect.x as u16,
            y: rect.y as u16,
            width: rect.width,
            height: rect.height,
        })
    }
}

/// A nonempty, unsigned controller window. Right and bottom are inclusive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Window {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

impl Window {
    pub fn new(x: u16, y: u16, width: u16, height: u16) -> Result<Self> {
        if width == 0
            || height == 0
            || x.checked_add(width - 1).is_none()
            || y.checked_add(height - 1).is_none()
        {
            return Err(DeviceError::InvalidArgument);
        }
        Ok(Self {
            x,
            y,
            width,
            height,
        })
    }

    pub const fn x(self) -> u16 {
        self.x
    }

    pub const fn y(self) -> u16 {
        self.y
    }

    pub const fn width(self) -> u16 {
        self.width
    }

    pub const fn height(self) -> u16 {
        self.height
    }

    pub const fn right(self) -> u16 {
        self.x + (self.width - 1)
    }

    pub const fn bottom(self) -> u16 {
        self.y + (self.height - 1)
    }

    pub const fn pixel_count(self) -> u32 {
        self.width as u32 * self.height as u32
    }

    pub const fn rect(self) -> Rect {
        Rect::new(self.x as i32, self.y as i32, self.width, self.height)
    }
}

/// Rotation from logical display axes to native panel axes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Orientation {
    Deg0,
    Deg90,
    Deg180,
    Deg270,
}

impl Orientation {
    pub const fn dimensions(self, native: Dimensions) -> Dimensions {
        match self {
            Self::Deg0 | Self::Deg180 => native,
            Self::Deg90 | Self::Deg270 => Dimensions::new(native.height, native.width),
        }
    }

    pub fn to_native(self, native: Dimensions, x: u16, y: u16) -> Result<(u16, u16)> {
        let logical = self.dimensions(native);
        if x >= logical.width || y >= logical.height {
            return Err(DeviceError::InvalidArgument);
        }
        Ok(match self {
            Self::Deg0 => (x, y),
            Self::Deg90 => (native.width - 1 - y, x),
            Self::Deg180 => (native.width - 1 - x, native.height - 1 - y),
            Self::Deg270 => (y, native.height - 1 - x),
        })
    }

    pub fn from_native(self, native: Dimensions, x: u16, y: u16) -> Result<(u16, u16)> {
        if x >= native.width || y >= native.height {
            return Err(DeviceError::InvalidArgument);
        }
        Ok(match self {
            Self::Deg0 => (x, y),
            Self::Deg90 => (y, native.width - 1 - x),
            Self::Deg180 => (native.width - 1 - x, native.height - 1 - y),
            Self::Deg270 => (native.height - 1 - y, x),
        })
    }
}
