use std::ops::Range;

use ratatui::style::Color;

use super::raster::{Canvas, Rgb, covered, near, over, shared};

pub type Point = (f32, f32);

#[derive(Clone, Debug, PartialEq)]
pub enum Mark<C = Color> {
    Area {
        points: Vec<Point>,
        color: C,
    },
    Line {
        points: Vec<Point>,
        color: C,
        dashed: bool,
    },
    Dot {
        at: Point,
        color: C,
    },
}

impl<C> Mark<C> {
    pub fn finite(mut self) -> Option<Self> {
        let real = |p: &Point| p.0.is_finite() && p.1.is_finite();
        let keep = match &mut self {
            Mark::Area { points, .. } | Mark::Line { points, .. } => {
                points.retain(real);
                !points.is_empty()
            }
            Mark::Dot { at, .. } => real(at),
        };
        keep.then_some(self)
    }

    pub fn recolor<D>(self, change: impl Fn(C) -> Option<D>) -> Option<Mark<D>> {
        Some(match self {
            Mark::Area { points, color } => Mark::Area {
                points,
                color: change(color)?,
            },
            Mark::Line {
                points,
                color,
                dashed,
            } => Mark::Line {
                points,
                color: change(color)?,
                dashed,
            },
            Mark::Dot { at, color } => Mark::Dot {
                at,
                color: change(color)?,
            },
        })
    }
}

pub const TINT: f32 = 0.24;

pub struct Frame {
    width: f32,
    height: f32,
    stroke: f32,
    dot: f32,
}

impl Frame {
    pub fn new((width, height): (usize, usize), unit: f32) -> Frame {
        let stroke = (unit * 0.27).max(1.5);
        Frame {
            width: width as f32,
            height: height as f32,
            stroke,
            dot: stroke * 1.9,
        }
    }

    pub fn margin_fits(&self, row: f32) -> bool {
        self.dot <= row
    }

    fn place(&self, (x, y): Point) -> Point {
        let inside = |v: f32, size: f32| {
            let margin = self.dot.min(size / 2.0);
            margin + v.clamp(0.0, 1.0) * (size - 2.0 * margin)
        };
        (inside(x, self.width), inside(1.0 - y, self.height))
    }

    pub fn edges(&self, marks: &[Mark<Rgb>], row: f32) -> Range<u16> {
        let heights = marks.iter().flat_map(|mark| match mark {
            Mark::Area { points, .. } | Mark::Line { points, .. } => &points[..],
            Mark::Dot { at, .. } => std::slice::from_ref(at),
        });
        let heights = heights.map(|at| self.place(*at).1);
        let (top, bottom) = heights.fold((f32::MAX, 0.0), |(top, bottom), y| {
            (f32::min(top, y), f32::max(bottom, y))
        });
        let row_of = |y: f32| (y.clamp(0.0, self.height) / row) as u16;
        row_of(top - self.dot - 1.0)..row_of(bottom + self.dot + 1.0) + 1
    }
}

pub fn filled(marks: &[Mark<Rgb>]) -> Vec<Mark<Rgb>> {
    let area = |mark: &Mark<Rgb>| match mark {
        Mark::Area { points, color } if points.len() > 1 => Some(Mark::Area {
            points: vec![(points.first()?.0, 1.0), (points.last()?.0, 1.0)],
            color: *color,
        }),
        _ => None,
    };
    marks.iter().filter_map(area).collect()
}

pub fn draw(canvas: &mut Canvas, frame: &Frame, top: usize, marks: &[Mark<Rgb>]) {
    let (stroke, dot) = (frame.stroke, frame.dot);
    let place = |at: Point| {
        let (x, y) = frame.place(at);
        (x, y - top as f32)
    };
    let path = |points: &[Point]| -> Vec<Point> { points.iter().map(|p| place(*p)).collect() };
    for mark in marks {
        match mark {
            Mark::Area { points, color } => {
                let floor = place((0.0, 0.0)).1;
                fill_under(canvas, &path(points), floor, *color);
            }
            Mark::Line {
                points,
                color,
                dashed,
            } => {
                let dash = dashed.then_some(stroke * 2.4);
                stroke_path(canvas, &path(points), stroke, dash, *color);
            }
            Mark::Dot { at, color } => canvas.dot(place(*at), dot, *color),
        }
    }
}

fn stroke_path(canvas: &mut Canvas, path: &[Point], width: f32, dash: Option<f32>, color: Rgb) {
    let mut stencil = Stencil::around(path, width, canvas);
    let mut walked = 0.0;
    for ends in path.windows(2) {
        let (a, b) = (ends[0], ends[1]);
        let length = (b.0 - a.0).hypot(b.1 - a.1);
        let Some(dash) = dash else {
            stencil.capsule(a, b, width / 2.0);
            continue;
        };
        let along = |s: f32| {
            let t = (s / length).clamp(0.0, 1.0);
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
        };
        let mut start = -(walked % (dash * 2.0));
        while start < length {
            if start + dash > 0.0 {
                stencil.capsule(along(start), along(start + dash), width / 2.0);
            }
            start += dash * 2.0;
        }
        walked += length;
    }
    for (x, rows) in stencil.touched.iter().enumerate() {
        for y in rows.clone() {
            let share = stencil.shares[stencil.at(x, y)];
            canvas.blend(x, stencil.top + y, color, share);
        }
    }
    canvas.shares = stencil.shares;
}

struct Stencil {
    top: usize,
    width: usize,
    height: usize,
    rows: Range<usize>,
    shares: Vec<f32>,
    touched: Vec<Range<usize>>,
}

impl Stencil {
    fn around(path: &[Point], stroke: f32, canvas: &mut Canvas) -> Stencil {
        let heights = path.iter().map(|p| p.1);
        let top = heights.clone().fold(f32::MAX, f32::min) - stroke;
        let bottom = heights.fold(0.0, f32::max) + stroke;
        let end = (bottom.ceil() as usize + 1).min(canvas.height);
        let top = (top.max(0.0) as usize).min(end);
        let (width, height) = (canvas.width, end - top);
        let held = shared(&canvas.rows, top..end);
        let rows = held.start - top..held.end.max(held.start) - top;
        let mut shares = std::mem::take(&mut canvas.shares);
        shares.clear();
        shares.resize(width * rows.len(), 0.0);
        Stencil {
            top,
            width,
            height,
            shares,
            touched: vec![height..0; if rows.is_empty() { 0 } else { width }],
            rows,
        }
    }

    fn at(&self, x: usize, y: usize) -> usize {
        (y - self.rows.start) * self.width + x
    }

    fn capsule(&mut self, a: Point, b: Point, radius: f32) {
        let within = |p: Point| (p.0, p.1 - self.top as f32);
        let (a, b) = (within(a), within(b));
        let bounds = [
            a.0.min(b.0) - radius,
            a.1.min(b.1) - radius,
            a.0.max(b.0) + radius,
            a.1.max(b.1) + radius,
        ];
        let rows = shared(&self.rows, near(bounds[1], bounds[3], self.height));
        if rows.is_empty() {
            return;
        }
        for touched in &mut self.touched[near(bounds[0], bounds[2], self.width)] {
            *touched = touched.start.min(rows.start)..touched.end.max(rows.end);
        }
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let squared = (dx * dx + dy * dy).max(f32::EPSILON);
        let distance = |x: f32, y: f32| {
            let t = (((x - a.0) * dx + (y - a.1) * dy) / squared).clamp(0.0, 1.0);
            (x - a.0 - t * dx).hypot(y - a.1 - t * dy) - radius
        };
        covered(
            (self.width, self.height),
            &rows,
            bounds,
            distance,
            |x, y, share| {
                let at = self.at(x, y);
                let known = &mut self.shares[at];
                *known = known.max(share);
            },
        );
    }
}

fn fill_under(canvas: &mut Canvas, path: &[Point], floor: f32, color: Rgb) {
    let (Some(first), Some(last)) = (path.first(), path.last()) else {
        return;
    };
    let columns = first.0 as usize..(last.0.ceil() as usize).min(canvas.width);
    let mut passed = 0;
    let line_at = |x: usize| {
        let center = x as f32 + 0.5;
        passed += path[passed..].iter().take_while(|p| p.0 < center).count();
        let next = passed.clamp(1, path.len().max(2) - 1);
        let (a, b) = (path.get(next - 1)?, path.get(next)?);
        let slope = (b.1 - a.1) / (b.0 - a.0).max(f32::EPSILON);
        Some(a.1 + slope * (center - a.0).clamp(0.0, (b.0 - a.0).max(0.0)))
    };
    let lines: Vec<f32> = columns.clone().map_while(line_at).collect();
    let top = lines.iter().copied().fold(floor, f32::min).max(0.0) as usize;
    let tint = over([0; 4], color, TINT);
    let rows = shared(&canvas.rows, top..floor.ceil().max(0.0) as usize);
    let mut quick = vec![false; rows.len()];
    for (y, quick) in rows.clone().zip(&mut quick) {
        let row = &mut canvas.row(y)[columns.start..][..lines.len()];
        let y = y as f32;
        if y + 1.0 <= floor && row.iter().all(|pixel| *pixel == [0; 4]) {
            *quick = true;
            for (pixel, line) in row.iter_mut().zip(&lines) {
                *pixel = if *line <= y { tint } else { [0; 4] };
            }
            continue;
        }
        for (pixel, line) in row.iter_mut().zip(&lines) {
            let covered = (y + 1.0 - line).min(floor - y);
            if covered > 0.0 {
                *pixel = over(*pixel, color, TINT * covered.min(1.0));
            }
        }
    }
    for (x, line) in columns.zip(&lines) {
        let y = *line as usize;
        let edge = rows.contains(&y) && quick[y - rows.start];
        if edge && *line > y as f32 {
            canvas.blend(x, y, color, TINT * (y as f32 + 1.0 - line));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINT: Rgb = Rgb(134, 217, 171);

    fn alpha(canvas: &Canvas, x: usize, y: usize) -> u8 {
        canvas.pixels[(y * canvas.width + x) * 4 + 3]
    }

    fn whole(size: (usize, usize), unit: f32, marks: &[Mark<Rgb>]) -> Canvas {
        let mut canvas = Canvas::new(size, 0..size.1);
        draw(&mut canvas, &Frame::new(size, unit), 0, marks);
        canvas
    }

    fn line(points: Vec<Point>, dashed: bool) -> Mark<Rgb> {
        Mark::Line {
            points,
            color: MINT,
            dashed,
        }
    }

    #[test]
    fn an_area_tints_below_its_line_only() {
        let points = vec![(0.0, 0.5), (1.0, 0.5)];
        let canvas = whole(
            (100, 60),
            10.0,
            &[Mark::Area {
                points,
                color: MINT,
            }],
        );
        assert_eq!(alpha(&canvas, 50, 10), 0);
        assert_eq!(alpha(&canvas, 50, 50), 61);
    }

    #[test]
    fn a_line_of_many_pieces_looks_like_one_piece() {
        let across = |pieces: u16| {
            let end = f32::from(pieces);
            let points = (0..=pieces).map(|at| (f32::from(at) / end, 0.3)).collect();
            whole((300, 40), 10.0, &[line(points, false)]).pixels
        };
        let far = across(1).into_iter().zip(across(240));
        assert!(far.into_iter().all(|(one, many)| one.abs_diff(many) <= 1));
    }

    #[test]
    fn an_area_along_the_top_shades_only_its_stretch() {
        let points = vec![(0.25, 1.0), (0.75, 1.0)];
        let color = MINT;
        let canvas = whole((100, 60), 10.0, &[Mark::Area { points, color }]);
        let shaded: Vec<_> = (0..100).filter(|x| alpha(&canvas, *x, 30) > 0).collect();
        assert!((26..=30).contains(&shaded[0]), "{shaded:?}");
        assert_eq!(shaded.len(), shaded[shaded.len() - 1] - shaded[0] + 1);
        assert!((70..=75).contains(&shaded[shaded.len() - 1]), "{shaded:?}");
    }

    #[test]
    fn a_dashed_line_has_gaps_and_a_solid_one_has_none() {
        let points = vec![(0.0, 0.5), (0.3, 0.5), (1.0, 0.5)];
        let gaps = |dashed| {
            let canvas = whole((200, 40), 10.0, &[line(points.clone(), dashed)]);
            (10..190).filter(|x| alpha(&canvas, *x, 20) == 0).count()
        };
        assert_eq!(gaps(false), 0);
        assert!(gaps(true) > 40);
    }

    #[test]
    fn odd_input_draws_without_panicking() {
        for points in [
            vec![],
            vec![(0.5, 0.5)],
            vec![(0.5, 0.2), (0.5, 0.9)],
            vec![(0.01, 0.16), (-0.17, -0.44)],
            vec![(0.0, f32::NAN), (1.0, 9.0)],
        ] {
            let marks: Vec<Mark<Rgb>> = [
                Mark::Area {
                    points: points.clone(),
                    color: MINT,
                },
                line(points.clone(), false),
                line(points, true),
                Mark::Dot {
                    at: (f32::NAN, 0.0),
                    color: MINT,
                },
            ]
            .into_iter()
            .filter_map(Mark::finite)
            .collect();
            assert_eq!(marks, marks.clone());
            whole((30, 20), 10.0, &marks);
            whole((1, 1), 10.0, &marks);
            whole((3, 3), 3.0, &marks);
        }
    }
}
