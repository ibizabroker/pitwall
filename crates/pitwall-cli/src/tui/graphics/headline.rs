use std::sync::LazyLock;

use ab_glyph::{Font, FontRef, ScaleFont, point};

use super::raster::{Canvas, Rgb};

pub const COLUMNS: u16 = 2;
pub const ROWS: u16 = 2;

static FONT: LazyLock<Option<FontRef<'static>>> =
    LazyLock::new(|| FontRef::try_from_slice(include_bytes!("font/headline.ttf")).ok());

pub fn can_draw(text: &str) -> bool {
    FONT.as_ref()
        .is_some_and(|font| text.chars().all(|c| font.glyph_id(c).0 != 0))
}

pub fn size(characters: usize, cell: (u16, u16)) -> (usize, usize) {
    let step = usize::from(COLUMNS * cell.0);
    (step * characters, usize::from(ROWS * cell.1))
}

pub fn draw(canvas: &mut Canvas, text: &str, cell: (u16, u16), color: Rgb) {
    let (step, height) = size(1, cell);
    let Some(font) = FONT.as_ref() else {
        return;
    };
    let advance = font.h_advance_unscaled(font.glyph_id('0')) / font.height_unscaled();
    let size = (step as f32 / advance).min(height as f32);
    let scaled = font.as_scaled(size);
    let baseline = (height as f32 - scaled.height()) / 2.0 + scaled.ascent();
    let slack = (step as f32 - size * advance) / 2.0;
    for (at, c) in text.chars().enumerate() {
        let origin = point((at * step) as f32 + slack, baseline);
        let glyph = font.glyph_id(c).with_scale_and_position(size, origin);
        let Some(outline) = font.outline_glyph(glyph) else {
            continue;
        };
        let min = outline.px_bounds().min;
        outline.draw(|x, y, coverage| {
            let (x, y) = (min.x + x as f32, min.y + y as f32);
            if x >= 0.0 && y >= 0.0 {
                canvas.blend(x as usize, y as usize, color, coverage);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INK: Rgb = Rgb(241, 236, 220);

    fn whole(text: &str, cell: (u16, u16)) -> Canvas {
        let size = size(text.chars().count(), cell);
        let mut canvas = Canvas::new(size, 0..size.1);
        draw(&mut canvas, text, cell, INK);
        canvas
    }

    #[test]
    fn a_headline_is_two_cells_per_character_and_two_rows_tall() {
        let canvas = whole("Tight", (14, 28));
        assert_eq!((canvas.width, canvas.height), (140, 56));
        for letter in 0..5 {
            let inked = (0..56).any(|y| {
                let start = (y * 140 + letter * 28) * 4;
                let row = &canvas.pixels[start..start + 28 * 4];
                row.chunks(4).any(|p| p[3] > 200)
            });
            assert!(inked, "letter {letter} is blank");
        }
    }

    #[test]
    fn letters_stay_inside_the_image_at_any_cell_shape() {
        for cell in [(8, 16), (14, 28), (10, 30), (9, 9)] {
            let canvas = whole("Ågj|", cell);
            let row = canvas.width * 4;
            let bottom = &canvas.pixels[canvas.pixels.len() - row..];
            assert!(bottom.chunks(4).all(|p| p[3] < 255), "{cell:?}");
        }
        whole("Å", (1, 1));
    }

    #[test]
    fn characters_the_font_lacks_are_reported() {
        assert!(can_draw("Claude's week runs out on Tuesday, 85° – 3 €"));
        assert!(!can_draw("状態"));
        assert!(!can_draw("ok ✳"));
    }
}
