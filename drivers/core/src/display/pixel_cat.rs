// SPDX-License-Identifier: Apache-2.0
use super::Rgb565;

pub const PIXEL_CAT_SIZE: u16 = 32;
const SIZE: usize = PIXEL_CAT_SIZE as usize;

// Each drawing cell corresponds to a two-by-two block of panel pixels.
const ART: [&[u8; SIZE / 2]; SIZE / 2] = [
    b"................",
    b"......#....#....",
    b".....###..##....",
    b".....#p####p#...",
    b"....##KWWWW##...",
    b"...#KKWWKWWWW#..",
    b"...#KOWWWWOWW#..",
    b"...#WWWnWWWW##..",
    b"....##WWWW##....",
    b".......#K#......",
    b"..###.#KWW#.....",
    b".#KKK##KWWW#....",
    b".#K#KKKWWWK#....",
    b"..#WWKWWWWKK#...",
    b"...####WW#K#....",
    b".......##.#.....",
];

const fn draw_art() -> [Rgb565; SIZE * SIZE] {
    let background = Rgb565::from_rgb888(245, 222, 203);
    let mut pixels = [background; SIZE * SIZE];
    let mut y = 0;
    while y < SIZE {
        let mut x = 0;
        while x < SIZE {
            pixels[y * SIZE + x] = match ART[y / 2][x / 2] {
                b'#' => Rgb565::BLACK,
                b'K' => Rgb565::from_rgb888(58, 55, 64),
                b'W' => Rgb565::WHITE,
                b'p' => Rgb565::from_rgb888(245, 156, 173),
                b'O' => Rgb565::from_rgb888(86, 167, 140),
                b'n' => Rgb565::from_rgb888(197, 91, 124),
                _ => background,
            };
            x += 1;
        }
        y += 1;
    }
    pixels
}

/// Original cow cat tile, expanded to RGB565 at compile time.
pub static PIXEL_CAT: [Rgb565; SIZE * SIZE] = draw_art();
