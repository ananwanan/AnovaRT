// SPDX-License-Identifier: Apache-2.0
extern crate std;

use super::*;
use std::vec::Vec;

const DEADLINE: u32 = 2;

#[derive(Debug, Eq, PartialEq)]
enum Operation {
    Initialize(Orientation, u32),
    Deinitialize(u32),
    Rotate(Orientation, u32),
    Repeat(Window, Rgb565, u32, u32),
    Pixels(Window, Vec<Rgb565>, u32),
    Sleep(u32),
    Wake(u32),
}

#[derive(Default)]
struct Controller {
    operations: Vec<Operation>,
    failure: Option<DeviceError>,
}

impl Controller {
    fn record(&mut self, operation: Operation) -> Result<()> {
        self.operations.push(operation);
        self.failure.take().map_or(Ok(()), Err)
    }
}

impl LcdController for Controller {
    fn initialize(&mut self, orientation: Orientation, deadline: u32) -> Result<Option<u32>> {
        self.record(Operation::Initialize(orientation, deadline))?;
        Ok(Some(0x1234))
    }

    fn deinitialize(&mut self, deadline: u32) -> Result<()> {
        self.record(Operation::Deinitialize(deadline))
    }

    fn set_orientation(&mut self, orientation: Orientation, deadline: u32) -> Result<()> {
        self.record(Operation::Rotate(orientation, deadline))
    }

    fn write_pixels(
        &mut self,
        window: Window,
        pixels: PixelSource<'_>,
        deadline: u32,
    ) -> Result<()> {
        match pixels {
            PixelSource::Repeat { color, count } => {
                assert_eq!(count, window.pixel_count());
                self.record(Operation::Repeat(window, color, count, deadline))
            }
            PixelSource::Slice(pixels) => {
                assert_eq!(pixels.len() as u32, window.pixel_count());
                self.record(Operation::Pixels(window, pixels.to_vec(), deadline))
            }
        }
    }

    fn sleep(&mut self, deadline: u32) -> Result<()> {
        self.record(Operation::Sleep(deadline))
    }

    fn wake(&mut self, deadline: u32) -> Result<()> {
        self.record(Operation::Wake(deadline))
    }
}

fn display(width: u16, height: u16) -> Display<Controller> {
    let mut display = Display::new(Controller::default(), Dimensions::new(width, height));
    assert_eq!(display.initialize(DEADLINE), Ok(Some(0x1234)));
    display.controller.operations.clear();
    display
}

#[test]
fn rgb565_encoding_and_channel_precision() {
    let cases = [
        ((255, 0, 0), Rgb565::RED, [0xf8, 0]),
        ((0, 255, 0), Rgb565::GREEN, [0x07, 0xe0]),
        ((0, 0, 255), Rgb565::BLUE, [0, 0x1f]),
        ((255, 255, 255), Rgb565::WHITE, [0xff, 0xff]),
        ((0, 0, 0), Rgb565::BLACK, [0, 0]),
        ((255, 255, 0), Rgb565::YELLOW, [0xff, 0xe0]),
        ((0, 255, 255), Rgb565::CYAN, [0x07, 0xff]),
        ((255, 0, 255), Rgb565::MAGENTA, [0xf8, 0x1f]),
    ];
    for ((r, g, b), color, bytes) in cases {
        assert_eq!(Rgb565::from_rgb888(r, g, b), color);
        assert_eq!(color.to_be_bytes(), bytes);
        assert_eq!(color.raw(), u16::from_be_bytes(bytes));
    }
    assert_eq!(Rgb565::from_rgb888(7, 3, 7), Rgb565::BLACK);
    assert_eq!(Rgb565::from_rgb888(8, 4, 8), Rgb565(0x0821));
    assert_eq!(Rgb565::RED.swap_red_blue(), Rgb565::BLUE);
    assert_eq!(Rgb565::YELLOW.swap_red_blue(), Rgb565::CYAN);
}

#[test]
fn rectangle_edges_clipping_and_overflow() {
    let area = Dimensions::new(10, 20);
    let clipped = Rect::new(-2, 18, 8, 5).clip(area).unwrap();
    assert_eq!(clipped, Window::new(0, 18, 6, 2).unwrap());
    assert_eq!((clipped.right(), clipped.bottom()), (5, 19));
    assert_eq!(clipped.pixel_count(), 12);
    assert_eq!(Rect::new(10, 0, 1, 1).clip(area), None);
    assert_eq!(Rect::new(0, 0, 0, 9).clip(area), None);
    assert_eq!(
        Rect::new(i32::MIN, i32::MAX, u16::MAX, u16::MAX).clip(area),
        None
    );

    let a = Rect::new(i32::MAX - 1, i32::MAX - 2, 8, 8);
    let b = Rect::new(i32::MAX, i32::MAX, 2, 1);
    assert_eq!(a.intersection(b), Some(b));
    assert_eq!(b.intersection(a), Some(b));
    assert_eq!(
        Window::new(u16::MAX, u16::MAX, 1, 1).unwrap().bottom(),
        u16::MAX
    );
    assert_eq!(
        Window::new(u16::MAX, 0, 2, 1),
        Err(DeviceError::InvalidArgument)
    );
    assert_eq!(Window::new(9, 0, 0, 1), Err(DeviceError::InvalidArgument));
}

#[test]
fn orientation_corners_and_round_trips() {
    let native = Dimensions::new(3, 7);
    let cases = [
        (Orientation::Deg0, native, (0, 0)),
        (Orientation::Deg90, Dimensions::new(7, 3), (2, 0)),
        (Orientation::Deg180, native, (2, 6)),
        (Orientation::Deg270, Dimensions::new(7, 3), (0, 6)),
    ];
    for (orientation, logical, origin) in cases {
        assert_eq!(orientation.dimensions(native), logical);
        assert_eq!(orientation.to_native(native, 0, 0), Ok(origin));
        for x in 0..logical.width {
            for y in 0..logical.height {
                let (nx, ny) = orientation.to_native(native, x, y).unwrap();
                assert_eq!(orientation.from_native(native, nx, ny), Ok((x, y)));
            }
        }
        assert_eq!(
            orientation.to_native(native, logical.width, 0),
            Err(DeviceError::InvalidArgument)
        );
        assert_eq!(
            orientation.from_native(native, 0, native.height),
            Err(DeviceError::InvalidArgument)
        );
        assert_eq!(
            orientation.to_native(Dimensions::new(0, 7), 0, 0),
            Err(DeviceError::InvalidArgument)
        );
    }
}

#[test]
fn bitmap_stride_empty_and_size_validation() {
    let mut display = display(3, 2);
    let pixels = [
        Rgb565(0),
        Rgb565(1),
        Rgb565(2),
        Rgb565(3),
        Rgb565(4),
        Rgb565(5),
        Rgb565(6),
        Rgb565(7),
        Rgb565(8),
    ];
    assert_eq!(
        display.write_pixels(Rect::new(-1, 0, 3, 3), &pixels, DEADLINE),
        Err(DeviceError::InvalidArgument)
    );
    assert_eq!(
        display.draw_bitmap(Rect::new(-1, -1, 3, 3), &pixels[..8], DEADLINE),
        Err(DeviceError::InvalidArgument)
    );
    assert_eq!(
        display.write_pixels(Rect::new(-1, 0, 0, 3), &[], DEADLINE),
        Ok(())
    );
    assert_eq!(
        display.draw_bitmap(Rect::new(i32::MAX, 0, 3, 3), &pixels, DEADLINE),
        Ok(())
    );
    assert!(display.controller.operations.is_empty());

    display
        .draw_bitmap(Rect::new(-1, -1, 3, 3), &pixels, DEADLINE)
        .unwrap();
    assert_eq!(
        display.controller.operations,
        [
            Operation::Pixels(
                Window::new(0, 0, 2, 1).unwrap(),
                pixels[4..6].to_vec(),
                DEADLINE
            ),
            Operation::Pixels(
                Window::new(0, 1, 2, 1).unwrap(),
                pixels[7..9].to_vec(),
                DEADLINE
            ),
        ]
    );
    display.controller.operations.clear();
    display
        .draw_bitmap(Rect::new(0, -1, 3, 3), &pixels, DEADLINE)
        .unwrap();
    assert_eq!(
        display.controller.operations,
        [Operation::Pixels(
            Window::new(0, 0, 3, 2).unwrap(),
            pixels[3..9].to_vec(),
            DEADLINE
        )]
    );
}

#[test]
fn line_clipping_preserves_phase_and_limits_extreme_endpoints() {
    let mut display = display(5, 5);
    let color = Rgb565::WHITE;
    let expected = [
        Operation::Repeat(Window::new(0, 2, 2, 1).unwrap(), color, 2, DEADLINE),
        Operation::Repeat(Window::new(2, 3, 2, 1).unwrap(), color, 2, DEADLINE),
        Operation::Repeat(Window::new(4, 4, 1, 1).unwrap(), color, 1, DEADLINE),
    ];
    display.draw_line((-3, 0), (5, 4), color, DEADLINE).unwrap();
    assert_eq!(display.controller.operations, expected);
    display.controller.operations.clear();
    display.draw_line((5, 4), (-3, 0), color, DEADLINE).unwrap();
    assert_eq!(display.controller.operations, expected);
    display.controller.operations.clear();
    display
        .draw_line((2, i32::MIN), (2, i32::MAX), color, DEADLINE)
        .unwrap();
    assert_eq!(
        display.controller.operations,
        [Operation::Repeat(
            Window::new(2, 0, 1, 5).unwrap(),
            color,
            5,
            DEADLINE
        )]
    );
    display.controller.operations.clear();
    display
        .draw_line((i32::MIN, i32::MIN), (i32::MAX, i32::MAX), color, DEADLINE)
        .unwrap();
    assert_eq!(display.controller.operations.len(), 5);
    for (position, operation) in (0..5).zip(&display.controller.operations) {
        assert_eq!(
            operation,
            &Operation::Repeat(
                Window::new(position, position, 1, 1).unwrap(),
                color,
                1,
                DEADLINE
            )
        );
    }
    display.controller.operations.clear();
    display
        .draw_line((0, -2), (3, -1), color, DEADLINE)
        .unwrap();
    assert!(display.controller.operations.is_empty());
    display.draw_line((4, 0), (3, 4), color, DEADLINE).unwrap();
    display.draw_line((0, 0), (0, 0), color, DEADLINE).unwrap();
    assert_eq!(
        display.controller.operations,
        [
            Operation::Repeat(Window::new(4, 0, 1, 2).unwrap(), color, 2, DEADLINE),
            Operation::Repeat(Window::new(3, 2, 1, 3).unwrap(), color, 3, DEADLINE),
            Operation::Repeat(Window::new(0, 0, 1, 1).unwrap(), color, 1, DEADLINE),
        ]
    );
}

#[test]
fn outline_clipping_does_not_draw_an_invented_viewport_edge() {
    let mut display = display(4, 4);
    display
        .draw_rect(Rect::new(-2, -2, 5, 5), Rgb565::BLUE, DEADLINE)
        .unwrap();
    assert_eq!(
        display.controller.operations,
        [
            Operation::Repeat(Window::new(0, 2, 3, 1).unwrap(), Rgb565::BLUE, 3, DEADLINE),
            Operation::Repeat(Window::new(2, 0, 1, 2).unwrap(), Rgb565::BLUE, 2, DEADLINE),
        ]
    );
}

#[test]
fn ascii_and_cat_pixels_use_partial_updates() {
    let mut display = display(40, 40);
    let output: &mut dyn DisplayDevice = &mut display;
    assert_eq!(
        output.draw_text(0, 0, "Anova\nRT", Rgb565::WHITE, Rgb565::BLACK, DEADLINE),
        Err(DeviceError::InvalidArgument)
    );
    output
        .draw_text(-6, 0, "Aa", Rgb565::WHITE, Rgb565::BLACK, DEADLINE)
        .unwrap();
    output
        .draw_bitmap(
            Rect::new(1, 8, PIXEL_CAT_SIZE, PIXEL_CAT_SIZE),
            &PIXEL_CAT,
            DEADLINE,
        )
        .unwrap();
    assert!(PIXEL_CAT.contains(&Rgb565::BLACK));
    assert!(PIXEL_CAT.contains(&Rgb565::WHITE));
    assert_eq!(display.controller.operations.len(), 2);
    let Operation::Pixels(window, pixels, deadline) = &display.controller.operations[0] else {
        panic!("text must send an RGB565 slice");
    };
    assert_eq!(*window, Window::new(0, 0, 6, 7).unwrap());
    assert_eq!(*deadline, DEADLINE);
    assert_eq!(pixels[0..6], [Rgb565::BLACK; 6]);
    assert_eq!(pixels[13..16], [Rgb565::WHITE; 3]);
    assert_eq!(
        display.controller.operations[1],
        Operation::Pixels(
            Window::new(1, 8, 32, 32).unwrap(),
            PIXEL_CAT.to_vec(),
            DEADLINE
        )
    );
}

#[test]
fn command_order_timeout_cancellation_and_buffer_reuse() {
    let mut display = Display::new(Controller::default(), Dimensions::new(2, 3));
    let rect = Rect::new(0, 0, 1, 1);
    assert_eq!(
        display.clear(Rgb565::BLACK, DEADLINE),
        Err(DeviceError::NotInitialized)
    );
    display.initialize(u32::MAX).unwrap();
    display.set_orientation(Orientation::Deg90, 0).unwrap();
    let mut pixels = [Rgb565::WHITE];
    display.controller.failure = Some(DeviceError::Cancelled);
    assert_eq!(
        display.write_pixels(rect, &pixels, DEADLINE),
        Err(DeviceError::Cancelled)
    );
    pixels[0] = Rgb565::RED;
    display.controller.failure = Some(DeviceError::Timeout);
    assert_eq!(
        display.write_pixels(rect, &pixels, DEADLINE),
        Err(DeviceError::Timeout)
    );
    assert_eq!(display.state(), DisplayState::Ready);
    display.sleep(3).unwrap();
    assert_eq!(
        display.write_pixels(rect, &pixels, DEADLINE),
        Err(DeviceError::InvalidState)
    );
    display.wake(4).unwrap();
    display.deinitialize(5).unwrap();
    assert_eq!(display.orientation(), Orientation::Deg0);
    assert_eq!(
        display.controller.operations,
        [
            Operation::Initialize(Orientation::Deg0, u32::MAX),
            Operation::Rotate(Orientation::Deg90, 0),
            Operation::Pixels(
                Window::new(0, 0, 1, 1).unwrap(),
                std::vec![Rgb565::WHITE],
                DEADLINE
            ),
            Operation::Pixels(
                Window::new(0, 0, 1, 1).unwrap(),
                std::vec![Rgb565::RED],
                DEADLINE
            ),
            Operation::Sleep(3),
            Operation::Wake(4),
            Operation::Deinitialize(5),
        ]
    );
}

#[test]
fn failed_initialization_and_uncertain_recovery_stay_faulted() {
    let mut display = Display::new(Controller::default(), Dimensions::new(2, 2));
    display.controller.failure = Some(DeviceError::Io);
    assert_eq!(display.initialize(DEADLINE), Err(DeviceError::Io));
    assert_eq!(display.state(), DisplayState::Faulted);
    assert_eq!(display.initialize(DEADLINE), Err(DeviceError::Faulted));
    assert_eq!(
        display.clear(Rgb565::BLACK, DEADLINE),
        Err(DeviceError::Faulted)
    );
    display.controller.failure = Some(DeviceError::Timeout);
    assert_eq!(display.deinitialize(DEADLINE), Err(DeviceError::Timeout));
    assert_eq!(display.state(), DisplayState::Faulted);
    display.deinitialize(DEADLINE).unwrap();
    display.initialize(DEADLINE).unwrap();

    display.controller.failure = Some(DeviceError::Faulted);
    assert_eq!(
        display.set_orientation(Orientation::Deg90, DEADLINE),
        Err(DeviceError::Faulted)
    );
    assert_eq!(display.orientation(), Orientation::Deg0);
    assert_eq!(display.state(), DisplayState::Faulted);
}
