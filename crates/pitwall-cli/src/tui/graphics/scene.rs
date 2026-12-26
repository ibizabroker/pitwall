use std::ops::Range;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::headline;
use super::plot::{self, Frame, Mark};
use super::raster::{Canvas, Rgb};
use crate::tui::ui::{Corner, text};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Card {
    pub area: Rect,
    pub fill: Rgb,
    pub outside: Rgb,
    pub border: Option<Rgb>,
    pub corner: Corner,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meter {
    pub area: Rect,
    pub fraction: f32,
    pub color: Rgb,
    pub track: Option<Rgb>,
    pub tick: Option<(f32, Rgb)>,
    pub thick: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Image {
    Box {
        card: Card,
    },
    Meter {
        meter: Meter,
    },
    Plot {
        columns: u16,
        rows: u16,
        band: (u16, u16),
        marks: Vec<Mark<Rgb>>,
    },
    Headline {
        text: String,
        color: Rgb,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub image: usize,
    pub source: Rect,
    pub area: Rect,
}

const METER_STEPS: f32 = 16.0;

pub struct Scene {
    screen: Rect,
    under_text: bool,
    cell: (u16, u16),
    pub images: Vec<Image>,
    pub tiles: Vec<Tile>,
}

impl Scene {
    pub fn new(screen: Rect, under_text: bool, cell: (u16, u16)) -> Scene {
        Scene {
            screen,
            under_text,
            cell,
            images: Vec::new(),
            tiles: Vec::new(),
        }
    }

    pub fn card(&mut self, card: Card) {
        let area = card.area;
        self.cover(area);
        if area.is_empty() {
            return;
        }
        let (columns, rows) = (area.width.min(3), area.height.min(3));
        let sprite = Card {
            area: Rect::new(0, 0, columns, rows),
            ..card
        };
        let spans = |start: u16, length: u16| {
            [
                (0, start, 1),
                (1, start.saturating_add(1), length.saturating_sub(2)),
                (
                    length.min(3) - 1,
                    start.saturating_add(length - 1),
                    u16::from(length > 1),
                ),
            ]
        };
        let mut parts = Vec::new();
        for (source_y, y, height) in spans(area.y, area.height) {
            for (source_x, x, width) in spans(area.x, area.width) {
                let side = source_x == 0 || source_x == columns - 1;
                let end = source_y == 0 || source_y == rows - 1;
                let drawn = if card.border.is_some() {
                    side || end
                } else {
                    side && end
                };
                if drawn && width > 0 && height > 0 {
                    let source = Rect::new(source_x, source_y, 1, 1);
                    parts.push((source, Rect::new(x, y, width, height)));
                }
            }
        }
        self.add(Image::Box { card: sprite }, parts);
    }

    pub fn meter(&mut self, meter: Meter) {
        let area = meter.area;
        let steps = f32::from(area.width) * METER_STEPS;
        let step = |v: f32| (v.clamp(0.0, 1.0) * steps).round() / steps;
        if area.is_empty() || !meter.fraction.is_finite() {
            return;
        }
        let whole = Rect::new(0, 0, area.width, 1);
        let meter = Meter {
            area: whole,
            fraction: match meter.fraction > 0.0 {
                true => step(meter.fraction).max(1.0 / steps),
                false => 0.0,
            },
            tick: meter
                .tick
                .filter(|(at, _)| at.is_finite())
                .map(|(at, color)| (step(at), color)),
            ..meter
        };
        self.add(
            Image::Meter { meter },
            vec![(whole, Rect { height: 1, ..area })],
        );
    }

    pub fn plot(&mut self, area: Rect, marks: Vec<Mark<Rgb>>) {
        let (columns, rows) = (area.width, area.height);
        let marks: Vec<_> = marks.into_iter().filter_map(Mark::finite).collect();
        let size = (pixels(columns, self.cell.0), pixels(rows, self.cell.1));
        let frame = Frame::new(size, f32::from(self.cell.0));
        let row = f32::from(self.cell.1);
        let edges = frame.edges(&marks, row);
        let mut add = |band: (u16, u16), marks, shown: Range<u16>| {
            let part = Rect {
                y: area.y.saturating_add(shown.start),
                height: shown.end - shown.start,
                ..area
            };
            let image = Image::Plot {
                columns,
                rows,
                band,
                marks,
            };
            self.add(image, vec![(Rect::new(0, 0, columns, band.1), part)]);
        };
        if marks.is_empty() || edges.end + 1 >= rows || !frame.margin_fits(row) {
            let start = if marks.is_empty() { 0 } else { edges.start };
            add((start, rows - start), marks, start..rows);
            return;
        }
        let below = plot::filled(&marks);
        add((edges.start, edges.end - edges.start), marks, edges.clone());
        if !below.is_empty() {
            add((rows - 2, 1), below.clone(), edges.end..rows - 1);
            add((rows - 1, 1), below, rows - 1..rows);
        }
    }

    pub fn headline(&mut self, area: Rect, text: &str, color: Rgb) -> bool {
        let columns = text
            .chars()
            .count()
            .saturating_mul(usize::from(headline::COLUMNS));
        if text.is_empty()
            || columns > usize::from(area.width)
            || area.height < headline::ROWS
            || !headline::can_draw(text)
        {
            return false;
        }
        let whole = Rect::new(0, 0, columns as u16, headline::ROWS);
        let image = Image::Headline {
            text: text.to_owned(),
            color,
        };
        self.add(
            image,
            vec![(
                whole,
                Rect {
                    x: area.x,
                    y: area.y,
                    ..whole
                },
            )],
        );
        true
    }

    pub fn blank(&self, whole: Rect) -> Scene {
        Scene::new(whole, self.under_text, self.cell)
    }

    pub fn page(&mut self, page: Scene, view: Rect, scroll: u16) {
        let shown = Rect::new(0, scroll, view.width, view.height);
        let mut parts = vec![Vec::new(); page.images.len()];
        for tile in page.tiles.iter().filter_map(|tile| tile.only(shown)) {
            let area = Rect {
                x: view.x + tile.area.x,
                y: view.y + (tile.area.y - scroll),
                ..tile.area
            };
            parts[tile.image].push((tile.source, area));
        }
        for (image, parts) in page.images.into_iter().zip(parts) {
            self.add(image, parts);
        }
    }

    pub fn cover(&mut self, area: Rect) {
        self.tiles = std::mem::take(&mut self.tiles)
            .into_iter()
            .flat_map(|tile| tile.without(area))
            .collect();
    }

    pub fn spare_text(&mut self, cells: &Buffer) {
        if self.under_text {
            return;
        }
        for (at, cell) in cells.content.iter().enumerate() {
            if cell.symbol() != " " {
                let (x, y) = cells.pos_of(at);
                self.cover(Rect::new(x, y, text::width(cell.symbol()), 1));
            }
        }
    }

    fn add(&mut self, image: Image, parts: Vec<(Rect, Rect)>) {
        let index = self.images.iter().position(|known| *known == image);
        let index = index.unwrap_or_else(|| {
            self.images.push(image);
            self.images.len() - 1
        });
        let screen = self.screen;
        self.tiles
            .extend(parts.into_iter().filter_map(|(source, area)| {
                Tile {
                    image: index,
                    source,
                    area,
                }
                .only(screen)
            }));
    }
}

impl Tile {
    fn only(&self, within: Rect) -> Option<Tile> {
        let area = self.area.intersection(within);
        let cut = |source: u16, length: u16, old: u16, start: u16, new_start: u16, new: u16| {
            if length == old {
                (source + (new_start - start), new)
            } else {
                (source, length)
            }
        };
        if area.is_empty() {
            return None;
        }
        let (old, source) = (self.area, self.source);
        let (x, width) = cut(source.x, source.width, old.width, old.x, area.x, area.width);
        let (y, height) = cut(
            source.y,
            source.height,
            old.height,
            old.y,
            area.y,
            area.height,
        );
        Some(Tile {
            image: self.image,
            source: Rect::new(x, y, width, height),
            area,
        })
    }

    fn without(self, hole: Rect) -> Vec<Tile> {
        let area = self.area;
        let hole = hole.intersection(area);
        if hole.is_empty() {
            return vec![self];
        }
        let around = [
            Rect::new(area.x, area.y, area.width, hole.y - area.y),
            Rect::new(
                area.x,
                hole.bottom(),
                area.width,
                area.bottom() - hole.bottom(),
            ),
            Rect::new(area.x, hole.y, hole.x - area.x, hole.height),
            Rect::new(
                hole.right(),
                hole.y,
                area.right() - hole.right(),
                hole.height,
            ),
        ];
        around.iter().filter_map(|part| self.only(*part)).collect()
    }
}

fn pixels(cells: u16, each: u16) -> usize {
    usize::from(cells) * usize::from(each)
}

impl Image {
    pub fn size(&self, cell: (u16, u16)) -> (usize, usize) {
        let (columns, rows) = match self {
            Image::Box { card } => (card.area.width, card.area.height),
            Image::Meter { meter } => (meter.area.width, 1),
            Image::Plot { columns, band, .. } => (*columns, band.1),
            Image::Headline { text, .. } => return headline::size(text.chars().count(), cell),
        };
        (pixels(columns, cell.0), pixels(rows, cell.1))
    }

    pub fn draw(&self, cell: (u16, u16), canvas: &mut Canvas) {
        let (cell_w, cell_h) = (f32::from(cell.0), f32::from(cell.1));
        match self {
            Image::Box { card } => {
                let (width, height) = (canvas.width as f32, canvas.height as f32);
                let radius = match card.corner {
                    Corner::Card => cell_w,
                    Corner::Button => cell_w * 0.65,
                    Corner::Pill => cell_w.min(cell_h / 2.0),
                };
                let whole = [0.0, 0.0, width, height];
                canvas.rounded(whole, 0.0, card.outside);
                canvas.rounded(whole, radius, card.border.unwrap_or(card.fill));
                if card.border.is_some() {
                    let line = (cell_w * 0.15).max(1.0).round();
                    let inner = [line, line, width - line, height - line];
                    canvas.rounded(inner, radius - line, card.fill);
                }
            }
            Image::Meter { meter } => {
                let width = canvas.width as f32;
                let thick = (cell_h * meter.thick).round().max(1.0);
                let top = ((cell_h - thick) / 2.0).floor();
                let bar = |end: f32| [0.0, top, end, top + thick];
                if let Some(track) = meter.track {
                    canvas.rounded(bar(width), thick / 2.0, track);
                }
                if meter.fraction > 0.0 {
                    let end = (width * meter.fraction).max(thick);
                    canvas.rounded(bar(end), thick / 2.0, meter.color);
                }
                if let Some((at, color)) = meter.tick {
                    let line = (cell_w * 0.2).max(1.0);
                    let left = (width * at - line / 2.0).clamp(0.0, width - line);
                    let bounds = [left, cell_h * 0.1, left + line, cell_h * 0.9];
                    canvas.rounded(bounds, 0.0, color);
                }
            }
            Image::Plot {
                columns,
                rows,
                band: (top, _),
                marks,
            } => {
                let size = (pixels(*columns, cell.0), pixels(*rows, cell.1));
                let frame = Frame::new(size, cell_w);
                let top = pixels(*top, cell.1);
                plot::draw(canvas, &frame, top, marks);
            }
            Image::Headline { text, color } => headline::draw(canvas, text, cell, *color),
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::style::Style;

    use super::*;

    fn whole(size: (usize, usize)) -> Canvas {
        Canvas::new(size, 0..size.1)
    }

    impl Image {
        pub fn whole(&self, cell: (u16, u16)) -> Canvas {
            let mut canvas = whole(self.size(cell));
            self.draw(cell, &mut canvas);
            canvas
        }
    }

    const CARD: Rgb = Rgb(21, 38, 31);
    const PAGE: Rgb = Rgb(14, 26, 22);

    fn scene() -> Scene {
        Scene::new(Rect::new(0, 0, 80, 24), true, (10, 20))
    }

    fn card(area: Rect, border: Option<Rgb>) -> Card {
        Card {
            area,
            fill: CARD,
            outside: PAGE,
            border,
            corner: Corner::Card,
        }
    }

    fn cells(scene: &Scene) -> usize {
        let mut seen = std::collections::HashSet::new();
        for position in scene.tiles.iter().flat_map(|tile| tile.area.positions()) {
            assert!(seen.insert(position), "two images at {position}");
        }
        seen.len()
    }

    #[test]
    fn a_card_is_its_fill_inside_and_the_colour_behind_it_at_the_corners() {
        let mut scene = scene();
        scene.card(card(Rect::new(0, 0, 20, 5), None));
        let canvas = scene.images[0].whole((14, 28));
        assert_eq!(canvas.pixels[..4], [14, 26, 22, 255]);
        let middle = canvas.pixels.len() / 2 + canvas.width * 2;
        assert_eq!(canvas.pixels[middle..middle + 4], [21, 38, 31, 255]);
    }

    #[test]
    fn a_meter_is_filled_as_far_as_its_fraction() {
        let mut scene = scene();
        let area = Rect::new(0, 0, 10, 1);
        let (color, track, tick) = (CARD, Some(PAGE), Some((f32::NAN, PAGE)));
        let mut meter = |fraction, track| {
            scene.meter(Meter {
                area,
                fraction,
                color,
                track,
                tick,
                thick: 0.4,
            });
        };
        for fraction in [0.0, 0.5, 1.0, f32::NAN] {
            meter(fraction, track);
        }
        meter(0.5, None);
        meter(0.0001, None);
        let filled = scene.images.iter().map(|image| {
            let canvas = image.whole((10, 20));
            let row = &canvas.pixels[canvas.width * 4 * 10..canvas.width * 4 * 11];
            row.chunks(4).filter(|p| p[..3] == [21, 38, 31]).count()
        });
        let filled: Vec<_> = filled.collect();
        assert_eq!(filled[0], 0);
        assert!((46..=50).contains(&filled[1]) && (96..=100).contains(&filled[2]));
        let seen = |image: &Image| {
            let canvas = image.whole((10, 20));
            canvas.pixels.chunks(4).filter(|p| p[3] > 0).count()
        };
        assert!(seen(&scene.images[1]) > seen(&scene.images[3]) * 3 / 2);
        assert!(seen(&scene.images[4]) > 0);
        assert_eq!(scene.images[0], scene.images[0].clone());
    }

    fn put_together(scene: &Scene, area: Rect, cell: (u16, u16)) -> Vec<u8> {
        let mut whole = whole((pixels(area.width, cell.0), pixels(area.height, cell.1)));
        let line = whole.width * 4;
        for tile in &scene.tiles {
            let image = scene.images[tile.image].whole(cell);
            for y in 0..pixels(tile.area.height, cell.1) {
                let from = (y % image.height) * line;
                let to = (pixels(tile.area.y, cell.1) + y) * line;
                whole.pixels[to..to + line].copy_from_slice(&image.pixels[from..from + line]);
            }
        }
        whole.pixels
    }

    #[test]
    fn a_chart_in_parts_looks_like_the_whole() {
        let mut seed = 5u32;
        let mut roll = |below: u32| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) % below
        };
        let (mut split, mut stretched) = (0, 0);
        for _ in 0..400 {
            let (columns, rows) = (roll(12) as u16 + 1, roll(12) as u16 + 1);
            let cell = [(10, 20), (3, 6), (14, 28), (40, 20), (9, 9)][roll(5) as usize];
            let (base, spread) = (roll(100), roll(40) + 1);
            let mut marks = Vec::new();
            for _ in 0..roll(4) {
                let mut at = |x: u32| {
                    let y = (base + roll(spread)) as f32 / 100.0;
                    (x as f32 / 10.0, if roll(40) == 0 { f32::NAN } else { y })
                };
                let points: Vec<_> = (0..11).step_by(3).map(&mut at).collect();
                let points = points[..roll(5) as usize].to_vec();
                marks.push(match roll(3) {
                    0 => Mark::Area {
                        points,
                        color: CARD,
                    },
                    1 => Mark::Dot {
                        at: (0.5, base as f32 / 100.0),
                        color: PAGE,
                    },
                    _ => Mark::Line {
                        points,
                        color: PAGE,
                        dashed: roll(2) == 0,
                    },
                });
            }
            let area = Rect::new(0, 0, columns, rows);
            let mut scene = Scene::new(area, true, cell);
            scene.plot(area, marks.clone());
            split += usize::from(scene.tiles.len() > 1);
            stretched += usize::from(scene.tiles.iter().any(|t| t.area.height > t.source.height));
            let parts = put_together(&scene, area, cell);
            let finite = marks.iter().cloned().filter_map(Mark::finite).collect();
            let whole = Image::Plot {
                columns,
                rows,
                band: (0, rows),
                marks: finite,
            }
            .whole(cell);
            let image = &scene.images[0];
            let (width, height) = image.size(cell);
            let mut strips = Vec::new();
            for start in (0..height).step_by(7) {
                let rows = start..height.min(start + 7);
                let mut strip = Canvas::new((width, height), rows);
                image.draw(cell, &mut strip);
                strips.append(&mut strip.pixels);
            }
            assert!(strips == image.whole(cell).pixels, "{cell:?} {image:?}");
            let near = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 1;
            assert!(
                parts.iter().zip(&whole.pixels).all(near),
                "{area} {cell:?} {marks:?}"
            );
        }
        assert!(split > 40 && stretched > 20, "{split} {stretched}");
    }

    #[test]
    fn a_dialog_hides_exactly_what_it_covers() {
        let mut scene = scene();
        scene.plot(Rect::new(10, 5, 20, 10), Vec::new());
        scene.cover(Rect::new(15, 8, 5, 3));
        assert_eq!(cells(&scene), 200 - 15);
        for tile in &scene.tiles {
            assert_eq!(tile.source.x, tile.area.x - 10);
            assert_eq!(tile.source.y, tile.area.y - 5);
        }
    }

    #[test]
    fn text_leaves_a_gap_only_where_images_cannot_go_under_it() {
        for (under_text, left) in [(true, 200), (false, 191)] {
            let mut scene = Scene::new(Rect::new(0, 0, 80, 24), under_text, (10, 20));
            scene.plot(Rect::new(0, 0, 20, 10), Vec::new());
            let mut cells_drawn = Buffer::empty(Rect::new(0, 0, 80, 24));
            cells_drawn.set_string(2, 2, "four 状態 x", Style::new());
            scene.spare_text(&cells_drawn);
            assert_eq!(cells(&scene), left);
        }
    }

    #[test]
    fn a_headline_that_does_not_fit_is_left_to_the_cells() {
        let mut scene = scene();
        let area = Rect::new(2, 3, 20, 2);
        assert!(!scene.headline(area, "Eleven char", CARD));
        assert!(!scene.headline(Rect { height: 1, ..area }, "Short", CARD));
        assert!(!scene.headline(area, "状態", CARD));
        assert_eq!(cells(&scene), 0);
        assert!(scene.headline(area, "Ten chars!", CARD));
        assert_eq!(cells(&scene), 40);
    }

    #[test]
    fn a_scrolled_page_shows_the_rest_of_an_image_at_its_edge() {
        let mut scene = scene();
        let mut page = scene.blank(Rect::new(0, 0, 60, 50));
        page.plot(Rect::new(4, 8, 20, 10), Vec::new());
        page.plot(Rect::new(4, 30, 20, 10), Vec::new());
        scene.page(page, Rect::new(2, 4, 60, 15), 12);
        let [tile] = &scene.tiles[..] else {
            panic!("{:?}", scene.tiles);
        };
        assert_eq!(tile.area, Rect::new(6, 4, 20, 6));
        assert_eq!(tile.source, Rect::new(0, 4, 20, 6));
    }

    #[test]
    fn nothing_is_placed_outside_the_screen() {
        let mut scene = scene();
        scene.card(card(Rect::new(70, 20, 30, 30), Some(CARD)));
        scene.plot(Rect::new(75, 0, 300, 4), Vec::new());
        let screen = scene.screen;
        assert!(scene.tiles.iter().all(|t| screen.union(t.area) == screen));
        assert_eq!(cells(&scene), 20 + 10 + 3);
    }
}
