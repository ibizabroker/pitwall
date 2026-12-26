use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub fn mix(self, other: Rgb, amount: f32) -> Rgb {
        let channel = |a: u8, b: u8| {
            (f32::from(a) + (f32::from(b) - f32::from(a)) * amount.clamp(0.0, 1.0)).round() as u8
        };
        Rgb(
            channel(self.0, other.0),
            channel(self.1, other.1),
            channel(self.2, other.2),
        )
    }
}

pub fn over(pixel: [u8; 4], color: Rgb, alpha: f32) -> [u8; 4] {
    if alpha >= 1.0 {
        return [color.0, color.1, color.2, 255];
    }
    let below = f32::from(pixel[3]) / 255.0;
    let total = alpha + below * (1.0 - alpha);
    let mixed = Rgb(pixel[0], pixel[1], pixel[2]).mix(color, alpha / total);
    [mixed.0, mixed.1, mixed.2, (total * 255.0).round() as u8]
}

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    pub rows: Range<usize>,
    pub pixels: Vec<u8>,
    pub shares: Vec<f32>,
}

pub fn near(start: f32, end: f32, size: usize) -> Range<usize> {
    let first = (start - 1.0).max(0.0) as usize;
    first.min(size)..(end.ceil().max(0.0) as usize + 1).min(size)
}

pub fn shared(a: &Range<usize>, b: Range<usize>) -> Range<usize> {
    a.start.max(b.start)..a.end.min(b.end)
}

pub fn covered(
    (width, height): (usize, usize),
    rows: &Range<usize>,
    [left, top, right, bottom]: [f32; 4],
    distance: impl Fn(f32, f32) -> f32,
    mut paint: impl FnMut(usize, usize, f32),
) {
    for y in shared(rows, near(top, bottom, height)) {
        for x in near(left, right, width) {
            let inside = 0.5 - distance(x as f32 + 0.5, y as f32 + 0.5);
            paint(x, y, inside.clamp(0.0, 1.0));
        }
    }
}

impl Canvas {
    pub fn new((width, height): (usize, usize), rows: Range<usize>) -> Canvas {
        Canvas {
            width,
            height,
            pixels: vec![0; width * rows.len() * 4],
            rows,
            shares: Vec::new(),
        }
    }

    pub fn turn_to(&mut self, rows: Range<usize>) {
        self.pixels.clear();
        self.pixels.resize(self.width * rows.len() * 4, 0);
        self.rows = rows;
    }

    pub fn row(&mut self, y: usize) -> &mut [[u8; 4]] {
        let start = (y - self.rows.start) * self.width * 4;
        self.pixels[start..start + self.width * 4].as_chunks_mut().0
    }

    pub fn blend(&mut self, x: usize, y: usize, color: Rgb, alpha: f32) {
        if x >= self.width || !self.rows.contains(&y) || alpha <= 0.0 {
            return;
        }
        let pixel = &mut self.row(y)[x];
        *pixel = over(*pixel, color, alpha);
    }

    fn shape(&mut self, bounds: [f32; 4], color: Rgb, distance: impl Fn(f32, f32) -> f32) {
        let size = (self.width, self.height);
        let rows = self.rows.clone();
        covered(size, &rows, bounds, distance, |x, y, share| {
            self.blend(x, y, color, share);
        });
    }

    pub fn rounded(&mut self, bounds: [f32; 4], radius: f32, color: Rgb) {
        let [left, top, right, bottom] = bounds;
        let (half_w, half_h) = ((right - left) / 2.0, (bottom - top) / 2.0);
        let radius = radius.min(half_w).min(half_h);
        self.shape(bounds, color, |x, y| {
            let level = x > left + radius && x < right - radius;
            if level && y > top + 1.0 && y < bottom - 1.0 {
                return -1.0;
            }
            let dx = (x - left - half_w).abs() - half_w + radius;
            let dy = (y - top - half_h).abs() - half_h + radius;
            dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
        });
    }

    pub fn dot(&mut self, (cx, cy): (f32, f32), radius: f32, color: Rgb) {
        let bounds = [cx - radius, cy - radius, cx + radius, cy + radius];
        self.shape(bounds, color, |x, y| (x - cx).hypot(y - cy) - radius);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: Rgb = Rgb(255, 0, 0);
    const BLUE: Rgb = Rgb(0, 0, 255);

    fn at(canvas: &Canvas, x: usize, y: usize) -> [u8; 4] {
        let start = (y * canvas.width + x) * 4;
        canvas.pixels[start..start + 4].try_into().unwrap()
    }

    #[test]
    fn painting_over_an_opaque_pixel_keeps_it_opaque() {
        let mut canvas = Canvas::new((1, 1), 0..1);
        canvas.blend(0, 0, RED, 1.0);
        canvas.blend(0, 0, BLUE, 0.5);
        assert_eq!(at(&canvas, 0, 0), [128, 0, 128, 255]);
        canvas.blend(5, 5, BLUE, 1.0);
    }
}
