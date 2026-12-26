use std::cmp::Reverse;
use std::collections::HashMap;

use miniz_oxide::deflate::core::{
    CompressorOxide, TDEFLFlush, compress_to_output, create_comp_flags_from_zip_params,
};

use super::raster::Canvas;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Pixels,
}

const DEFLATE_LEVEL: i32 = 1;
const PIXELS_AT_A_TIME: usize = 1 << 16;

type Run = ([u8; 4], u32);

pub struct Packer {
    format: Format,
    deflate: CompressorOxide,
}

impl Packer {
    pub fn new(format: Format) -> Packer {
        let deflate = CompressorOxide::new(create_comp_flags_from_zip_params(DEFLATE_LEVEL, 1, 0));
        Packer { format, deflate }
    }

    pub fn pack(&mut self, size: (usize, usize), draw: impl Fn(&mut Canvas)) -> Vec<u8> {
        self.deflate.reset();
        let mut out = Vec::new();
        match self.format {
            Format::Png => self.png(size, draw, &mut out),
            Format::Pixels => {
                strips(size, draw, |pixels| self.push(pixels, &mut out));
                self.finish(&mut out);
            }
        }
        out
    }

    fn png(&mut self, size: (usize, usize), draw: impl Fn(&mut Canvas), out: &mut Vec<u8>) {
        let mut runs = Vec::new();
        strips(size, draw, |pixels| add_runs(&mut runs, pixels));
        let (colors, index) = palette(&runs);
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        chunk(out, b"IHDR", |out| {
            out.extend_from_slice(&(size.0 as u32).to_be_bytes());
            out.extend_from_slice(&(size.1 as u32).to_be_bytes());
            out.extend_from_slice(&[8, 3, 0, 0, 0]);
        });
        chunk(out, b"PLTE", |out| {
            out.extend(colors.iter().flat_map(|c| [c[0], c[1], c[2]]));
        });
        chunk(out, b"tRNS", |out| out.extend(colors.iter().map(|c| c[3])));
        chunk(out, b"IDAT", |out| {
            let mut row = vec![0; size.0 + 1];
            let mut at = 1;
            for (color, length) in runs {
                let (index, mut left) = (index[&color], length as usize);
                while left > 0 {
                    let end = row.len().min(at + left);
                    row[at..end].fill(index);
                    (left, at) = (left - (end - at), end);
                    if at == row.len() {
                        self.push(&row, out);
                        at = 1;
                    }
                }
            }
            self.finish(out);
        });
        chunk(out, b"IEND", |_| {});
    }

    fn push(&mut self, data: &[u8], out: &mut Vec<u8>) {
        self.deflate(data, TDEFLFlush::None, out);
    }

    fn finish(&mut self, out: &mut Vec<u8>) {
        self.deflate(&[], TDEFLFlush::Finish, out);
    }

    fn deflate(&mut self, data: &[u8], flush: TDEFLFlush, out: &mut Vec<u8>) {
        compress_to_output(&mut self.deflate, data, flush, |packed| {
            out.extend_from_slice(packed);
            true
        });
    }
}

fn strips(
    (width, height): (usize, usize),
    draw: impl Fn(&mut Canvas),
    mut take: impl FnMut(&[u8]),
) {
    let rows = (PIXELS_AT_A_TIME / width.max(1)).max(1);
    let mut canvas = Canvas::new((width, height), 0..0);
    for start in (0..height).step_by(rows) {
        canvas.turn_to(start..height.min(start + rows));
        draw(&mut canvas);
        take(&canvas.pixels);
    }
}

fn add_runs(runs: &mut Vec<Run>, pixels: &[u8]) {
    let mut rest = pixels.as_chunks::<4>().0;
    while let Some(first) = rest.first() {
        let length = run(rest, *first);
        let [red, green, blue, alpha] = *first;
        let color = [red, green, blue, ((u16::from(alpha) + 8) / 17 * 17) as u8];
        match runs.last_mut() {
            Some((last, count)) if *last == color => *count += length as u32,
            _ => runs.push((color, length as u32)),
        }
        rest = &rest[length..];
    }
}

fn palette(runs: &[Run]) -> (Vec<[u8; 4]>, HashMap<[u8; 4], u8>) {
    let mut uses: HashMap<[u8; 4], usize> = HashMap::new();
    for (color, length) in runs {
        *uses.entry(*color).or_default() += *length as usize;
    }
    let mut colors: Vec<[u8; 4]> = uses.keys().copied().collect();
    colors.sort_unstable_by_key(|color| (Reverse(uses[color]), *color));
    let rare = colors.split_off(colors.len().min(256));
    let mut index: HashMap<[u8; 4], u8> = colors.iter().copied().zip(0..=u8::MAX).collect();
    for color in rare {
        let apart = |other: &[u8; 4]| -> u32 {
            let channels = color.iter().zip(other);
            channels
                .map(|(a, b)| u32::from(a.abs_diff(*b)).pow(2))
                .sum()
        };
        let nearest = (0..=u8::MAX)
            .zip(&colors)
            .min_by_key(|(_, other)| apart(other));
        index.insert(color, nearest.map_or(0, |(at, _)| at));
    }
    (colors, index)
}

fn run(pixels: &[[u8; 4]], color: [u8; 4]) -> usize {
    let same = |pixel: &[u8; 4]| u32::from_ne_bytes(*pixel) == u32::from_ne_bytes(color);
    let (blocks, _) = pixels.as_chunks::<16>();
    let alike = |block: &&[[u8; 4]; 16]| block.iter().fold(true, |all, pixel| all & same(pixel));
    let whole = 16 * blocks.iter().take_while(alike).count();
    whole
        + pixels[whole..]
            .iter()
            .take_while(|pixel| same(pixel))
            .count()
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], fill: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(kind);
    fill(out);
    let length = (out.len() - start - 8) as u32;
    out[start..start + 4].copy_from_slice(&length.to_be_bytes());
    let checksum = checksum(&out[start + 4..]);
    out.extend_from_slice(&checksum.to_be_bytes());
}

pub fn checksum(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut byte = 0;
        while byte < 256 {
            let mut sum = byte as u32;
            let mut bit = 0;
            while bit < 8 {
                sum = (sum >> 1) ^ (0xedb8_8320 & (sum & 1).wrapping_neg());
                bit += 1;
            }
            table[byte] = sum;
            byte += 1;
        }
        table
    };
    !data.iter().fold(u32::MAX, |sum, byte| {
        (sum >> 8) ^ TABLE[usize::from(sum as u8 ^ byte)]
    })
}

#[cfg(test)]
mod tests {
    use super::super::raster::Rgb;
    use super::*;

    #[test]
    fn the_checksum_matches_the_png_standard() {
        assert_eq!(checksum(b"IEND"), 0xae42_6082);
    }

    fn indexed(pixels: &[u8]) -> (Vec<[u8; 4]>, Vec<u8>) {
        let mut runs = Vec::new();
        add_runs(&mut runs, pixels);
        let (colors, index) = palette(&runs);
        let runs = runs.iter();
        let indexes = runs.flat_map(|(color, length)| vec![index[color]; *length as usize]);
        (colors, indexes.collect())
    }

    #[test]
    fn a_picture_with_few_colours_keeps_them_exactly() {
        let mut canvas = Canvas::new((3, 1), 0..1);
        canvas.blend(0, 0, Rgb(1, 2, 3), 1.0);
        canvas.blend(2, 0, Rgb(250, 9, 77), 0.6);
        let (colors, indexes) = indexed(&canvas.pixels);
        let pixels: Vec<u8> = indexes
            .iter()
            .flat_map(|i| colors[usize::from(*i)])
            .collect();
        assert_eq!(pixels, canvas.pixels);
    }

    #[test]
    fn a_picture_with_many_colours_keeps_its_main_one_exact() {
        let mint = [134, 217, 171, 255];
        let mut canvas = Canvas::new((64, 64), 0..64);
        for (at, pixel) in canvas.pixels.chunks_mut(4).enumerate() {
            let noise = [(at / 16) as u8, (at * 7) as u8, (at * 3) as u8, 255];
            pixel.copy_from_slice(if at % 4 == 0 { &mint } else { &noise });
        }
        let (colors, indexes) = indexed(&canvas.pixels);
        assert_eq!((colors.len(), indexes.len()), (256, 64 * 64));
        assert_eq!(colors[usize::from(indexes[0])], mint);
    }
}
