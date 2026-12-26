use std::fmt::Arguments;
use std::io::Write;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use super::encode::Format;
use super::raster::Rgb;

pub const CLEAR: &[u8] = b"\x1b_Ga=d,d=A,q=2\x1b\\";
pub const RESET_BACKGROUND: &[u8] = b"\x1b]111\x1b\\";
const CHUNK: usize = 3072;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub source: [u16; 4],
    pub area: [u16; 4],
    pub under_text: bool,
}

pub fn upload(out: &mut Vec<u8>, image: u32, size: (usize, usize), packed: &[u8], format: Format) {
    let packing = match format {
        Format::Png => "f=100",
        Format::Pixels => "f=32,o=z",
    };
    let last = packed.len().div_ceil(CHUNK) - 1;
    for (at, chunk) in packed.chunks(CHUNK).enumerate() {
        let more = u8::from(at < last);
        if at == 0 {
            let (w, h) = size;
            push(
                out,
                format_args!("\x1b_Ga=t,{packing},i={image},s={w},v={h},q=2,m={more};"),
            );
        } else {
            push(out, format_args!("\x1b_Gq=2,m={more};"));
        }
        let start = out.len();
        out.resize(start + chunk.len().div_ceil(3) * 4, 0);
        let written = STANDARD.encode_slice(chunk, &mut out[start..]);
        debug_assert_eq!(written, Ok(out.len() - start));
        out.extend_from_slice(b"\x1b\\");
    }
}

pub fn place(out: &mut Vec<u8>, image: u32, placement: u32, to: &Placement) {
    let [x, y, w, h] = to.source;
    let [column, row, columns, rows] = to.area;
    push(out, format_args!("\x1b[{};{}H", row + 1, column + 1));
    push(
        out,
        format_args!("\x1b_Ga=p,i={image},p={placement},x={x},y={y},w={w},h={h}"),
    );
    let z = -i32::from(to.under_text);
    push(
        out,
        format_args!(",c={columns},r={rows},z={z},C=1,q=2\x1b\\"),
    );
}

pub fn remove(out: &mut Vec<u8>, image: u32, placement: u32) {
    push(
        out,
        format_args!("\x1b_Ga=d,d=i,i={image},p={placement},q=2\x1b\\"),
    );
}

pub fn free(out: &mut Vec<u8>, image: u32) {
    push(out, format_args!("\x1b_Ga=d,d=I,i={image},q=2\x1b\\"));
}

pub fn set_background(out: &mut Vec<u8>, Rgb(red, green, blue): Rgb) {
    push(
        out,
        format_args!("\x1b]11;rgb:{red:02x}/{green:02x}/{blue:02x}\x1b\\"),
    );
}

fn push(out: &mut Vec<u8>, text: Arguments<'_>) {
    let _ = out.write_fmt(text);
}
