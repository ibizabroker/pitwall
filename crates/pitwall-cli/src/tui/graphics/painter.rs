use std::io::{self, Write};
use std::time::Duration;

use crate::config::GraphicsChoice;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

use super::Graphics;
use super::probe::OwnColors;
use super::raster::Rgb;
use super::scene::{self, Card, Scene};
use crate::tui::ui::theme::{Depth, Theme};
use crate::tui::ui::{Fill, Tier, Tone, Underlay};

pub struct Painter {
    graphics: Option<Graphics>,
    tier: Tier,
    known: bool,
}

impl Painter {
    pub fn detect(choice: GraphicsChoice) -> Painter {
        Painter {
            graphics: Graphics::detect(choice),
            tier: Tier::Standard,
            known: false,
        }
    }

    pub fn depth(&self, told: Depth) -> Depth {
        match (&self.graphics, told) {
            (Some(_), Depth::Basic | Depth::Indexed) => Depth::True,
            _ => told,
        }
    }

    pub fn begin(&mut self, theme: &Theme) -> Tier {
        self.known = rgb(theme.fill(Fill::Page).bg.unwrap_or_default()).is_some();
        let settled = |graphics: &Graphics| graphics.wait().is_none_or(|left| left.is_zero());
        self.tier = match &self.graphics {
            Some(graphics) if self.known && settled(graphics) => Tier::Rich,
            _ => Tier::Standard,
        };
        self.tier
    }

    pub fn keep_own_colors(&self, cells: &mut Buffer) {
        let Some(graphics) = self.graphics.as_ref().filter(|_| self.known) else {
            return;
        };
        let OwnColors { text, page } = graphics.terminal.own;
        let color = |Rgb(red, green, blue)| Color::Rgb(red, green, blue);
        for cell in &mut cells.content {
            if cell.bg == Color::Reset {
                cell.bg = color(page);
                if cell.fg == Color::Reset {
                    cell.fg = color(text);
                }
            }
        }
    }

    pub fn present(
        &mut self,
        out: &mut impl Write,
        cells: &Buffer,
        theme: &Theme,
        under: &[Underlay],
    ) -> io::Result<()> {
        let scene = self.compose(cells, theme, under);
        let page = rgb(theme.fill(Fill::Page).bg.unwrap_or_default());
        match &mut self.graphics {
            Some(graphics) => graphics.present(scene, page, out),
            None => Ok(()),
        }
    }

    fn compose(&mut self, cells: &Buffer, theme: &Theme, under: &[Underlay]) -> Option<Scene> {
        let rich = self.tier == Tier::Rich;
        let graphics = self.graphics.as_mut().filter(|_| rich)?;
        let mut scene = graphics.scene(cells.area)?;
        let tick = rgb(theme.pen(Tone::Ink).fg.unwrap_or_default());
        fill(&mut scene, under, tick);
        scene.spare_text(cells);
        Some(scene)
    }

    pub fn resized(&mut self) {
        if let Some(graphics) = &mut self.graphics {
            graphics.resized();
        }
    }

    pub fn moved(&mut self) {
        if let Some(graphics) = &mut self.graphics {
            graphics.moved();
        }
    }

    pub fn wait(&self) -> Option<Duration> {
        let drawing = self.graphics.as_ref().filter(|_| self.known);
        drawing.and_then(Graphics::wait)
    }
}

fn fill(scene: &mut Scene, under: &[Underlay], tick_color: Option<Rgb>) {
    for underlay in under {
        let _ = add(scene, underlay, tick_color);
    }
}

fn add(scene: &mut Scene, underlay: &Underlay, tick_color: Option<Rgb>) -> Option<()> {
    match underlay {
        Underlay::Box {
            area,
            fill,
            outside,
            border,
            corner,
        } => scene.card(Card {
            area: *area,
            fill: rgb(*fill)?,
            outside: rgb(*outside)?,
            border: border.and_then(rgb),
            corner: *corner,
        }),
        Underlay::Meter {
            area,
            fraction,
            colour,
            track,
            tick,
            thick,
        } => scene.meter(scene::Meter {
            area: *area,
            fraction: *fraction,
            color: rgb(*colour)?,
            track: track.and_then(rgb),
            tick: tick.zip(tick_color),
            thick: *thick,
        }),
        Underlay::Plot { area, marks } => {
            let marks = marks.iter().cloned();
            scene.plot(*area, marks.filter_map(|mark| mark.recolor(rgb)).collect());
        }
        Underlay::Headline { area, text, colour } => {
            scene.headline(*area, text, rgb(*colour)?);
        }
        Underlay::Cover { area } => scene.cover(*area),
        Underlay::Page {
            area,
            scroll,
            under,
        } => {
            let whole = Rect::new(0, 0, area.width, scroll.saturating_add(area.height));
            let mut page = scene.blank(whole);
            fill(&mut page, under, tick_color);
            scene.page(page, *area, *scroll);
        }
    }
    Some(())
}

fn rgb(color: Color) -> Option<Rgb> {
    match color {
        Color::Rgb(red, green, blue) => Some(Rgb(red, green, blue)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
    use ratatui::style::Style;

    use super::super::encode::Format;
    use super::super::model::Model;
    use super::super::probe::{Habits, Terminal, UNTOLD};
    use super::*;
    use crate::tui::graphics::Mark;
    use crate::tui::screens::testing::with_world;
    use crate::tui::shell::Shell;
    use crate::tui::ui::theme::Look;

    fn painter(under_text: bool) -> Painter {
        let habits = Habits {
            under_text,
            survives_text: under_text,
        };
        Painter {
            graphics: Some(Graphics::new(Terminal {
                cell: (4, 8),
                format: Format::Png,
                habits,
                own: UNTOLD,
            })),
            tier: Tier::Standard,
            known: false,
        }
    }

    fn theme(look: Look) -> Theme {
        Theme::new(look, Depth::True)
    }

    struct Seen<'a> {
        page: char,
        plain: &'a Buffer,
        rich: &'a Buffer,
        images: &'a Model,
    }

    fn tour(under_text: bool, mut see: impl FnMut(Seen)) {
        with_world(|world| {
            let mut scrolled = 0;
            for (width, height) in [(56, 40), (80, 24), (132, 40), (208, 72)] {
                let area = Rect::new(0, 0, width, height);
                let mut painter = painter(under_text);
                let mut shell = Shell::new(theme(Look::RacingGreen), Tier::Standard);
                let mut images = Model::new(width, height);
                let key = |code| Event::Key(KeyEvent::from(code));
                let wheel = Event::Mouse(MouseEvent {
                    kind: MouseEventKind::ScrollDown,
                    column: width / 2,
                    row: height / 2,
                    modifiers: KeyModifiers::NONE,
                });
                for page in "12345?,/".chars() {
                    let _ = shell.on_event(key(KeyCode::Char(page)), Some(world));
                    for step in 0..3 {
                        let mut plain = Buffer::empty(area);
                        shell.tier = Tier::Standard;
                        shell.draw(&mut plain, Some(world));
                        let mut rich = Buffer::empty(area);
                        shell.tier = painter.begin(&shell.theme);
                        assert_eq!(shell.tier, Tier::Rich);
                        shell.draw(&mut rich, Some(world));
                        let scene = painter.compose(&rich, &shell.theme, &shell.under);
                        images.feed(&painter.graphics.as_mut().unwrap().frame(scene, None));
                        see(Seen {
                            page,
                            plain: &plain,
                            rich: &rich,
                            images: &images,
                        });
                        let moved = shell.on_event(wheel.clone(), Some(world)).1;
                        scrolled += usize::from(moved && step == 0);
                    }
                    let _ = shell.on_event(key(KeyCode::Esc), Some(world));
                }
            }
            assert!(scrolled > 0, "no page was long enough to scroll");
        });
    }

    #[test]
    fn what_the_cells_leave_to_an_image_is_covered_by_one_on_every_page() {
        tour(true, |seen| {
            assert!(!seen.images.looks().is_empty());
            for (at, plain) in seen.plain.content.iter().enumerate() {
                let (x, y) = seen.plain.pos_of(at);
                let left_out = plain.symbol() != " " && seen.rich[(x, y)].symbol() == " ";
                assert!(
                    !left_out || seen.images.covers(x.into(), y.into()),
                    "{:?} at {x},{y} is gone",
                    plain.symbol()
                );
            }
        });
    }

    #[test]
    fn a_dialog_takes_away_the_images_of_the_page_it_dims() {
        let mut dialogs = 0;
        tour(true, |seen| {
            let Rect { width, height, .. } = seen.rich.area;
            if height >= 40 {
                let mut header = (0..width).flat_map(|x| (0..2u16).map(move |y| (x, y)));
                let shown = header.any(|(x, y)| seen.images.covers(x.into(), y.into()));
                assert_eq!(
                    shown,
                    seen.page != '/',
                    "{:?} at {width}x{height}",
                    seen.page
                );
                dialogs += usize::from(seen.page == '/');
            }
        });
        assert!(dialogs > 0);
    }

    #[test]
    fn no_image_of_the_page_lies_behind_text_even_under_a_dialog() {
        for under_text in [true, false] {
            tour(under_text, |seen| {
                for (at, cell) in seen.rich.content.iter().enumerate() {
                    let (x, y) = seen.rich.pos_of(at);
                    let text = !matches!(cell.symbol(), " " | "▌" | "▐");
                    let shared = text && seen.images.covers(x.into(), y.into());
                    assert!(!shared, "{:?} at {x},{y}", cell.symbol());
                }
            });
        }
    }

    #[test]
    fn text_on_an_image_keeps_its_cells_where_images_are_drawn_on_top() {
        let area = Rect::new(0, 0, 20, 5);
        let mut cells = Buffer::empty(area);
        cells.set_string(3, 2, "42%", Style::new());
        let at = (0.5, 0.5);
        let color = Color::Rgb(1, 2, 3);
        let marks = vec![Mark::Dot { at, color }];
        for under_text in [true, false] {
            let mut painter = painter(under_text);
            let paper = theme(Look::Paper);
            painter.begin(&paper);
            let plot = Underlay::Plot {
                area,
                marks: marks.clone(),
            };
            let scene = painter.compose(&cells, &paper, &[plot]);
            let mut images = Model::new(20, 5);
            images.feed(&painter.graphics.as_mut().unwrap().frame(scene, None));
            assert!(images.covers(2, 2) && images.covers(6, 2));
            assert_eq!(images.covers(4, 2), under_text);
        }
    }

    #[test]
    fn a_terminal_with_images_gets_every_colour_unless_none_are_wanted() {
        for told in [Depth::Basic, Depth::Indexed, Depth::True] {
            assert_eq!(painter(true).depth(told), Depth::True);
        }
        assert_eq!(painter(true).depth(Depth::Mono), Depth::Mono);
        let mut without = painter(true);
        without.graphics = None;
        assert_eq!(without.depth(Depth::Basic), Depth::Basic);
    }

    #[test]
    fn a_theme_of_the_terminals_own_colours_stays_in_cells_and_does_not_wake_the_loop() {
        let mut painter = painter(true);
        painter.resized();
        assert_eq!(painter.begin(&theme(Look::Terminal)), Tier::Standard);
        assert_eq!(painter.wait(), None);
        assert_eq!(
            painter.begin(&theme(Look::Paper)),
            Tier::Standard,
            "settling"
        );
        assert!(painter.wait().is_some());
        let graphics = painter.graphics.as_mut().unwrap();
        graphics.resized_to(None, Instant::now() - Duration::from_secs(1));
        assert_eq!(painter.begin(&theme(Look::Paper)), Tier::Rich);
        let cells = Buffer::empty(Rect::new(0, 0, 20, 5));
        assert!(painter.compose(&cells, &theme(Look::Paper), &[]).is_some());
        assert_eq!(painter.wait(), None);
    }

    #[test]
    fn a_theme_change_a_resize_and_a_reconnect_leave_what_a_new_start_draws() {
        with_world(|world| {
            let area = Rect::new(0, 0, 132, 40);
            let frame = |painter: &mut Painter, model: &mut Model, look: Look| {
                let mut shell = Shell::new(theme(look), Tier::Standard);
                let mut cells = Buffer::empty(area);
                shell.tier = painter.begin(&shell.theme);
                shell.draw(&mut cells, Some(world));
                let scene = painter.compose(&cells, &shell.theme, &shell.under);
                model.feed(&painter.graphics.as_mut().unwrap().frame(scene, None));
            };
            let mut running = painter(true);
            let mut screen = Model::new(area.width, area.height);
            for (look, moved) in [
                (Look::RacingGreen, false),
                (Look::Paper, false),
                (Look::Terminal, false),
                (Look::Paper, true),
                (Look::RacingGreen, true),
            ] {
                if moved {
                    running.resized();
                    frame(&mut running, &mut screen, look);
                    assert_eq!((screen.looks().len(), screen.image_count()), (0, 0));
                    std::thread::sleep(running.wait().unwrap());
                }
                frame(&mut running, &mut screen, look);
                let mut fresh = Model::new(area.width, area.height);
                frame(&mut painter(true), &mut fresh, look);
                assert_eq!(screen.looks(), fresh.looks(), "{look:?}");
                assert_eq!(screen.looks().is_empty(), look == Look::Terminal);
            }
        });
    }

    #[test]
    fn the_terminals_own_colours_are_kept_only_while_the_page_is_pitwalls() {
        let light = OwnColors {
            text: Rgb(1, 2, 3),
            page: Rgb(250, 251, 252),
        };
        let mut cells = Buffer::empty(Rect::new(0, 0, 4, 1));
        cells[(1, 0)].fg = Color::Yellow;
        cells[(2, 0)].bg = Color::Yellow;
        let kept = |painter: &mut Painter, look| {
            painter.begin(&theme(look));
            let mut cells = cells.clone();
            painter.keep_own_colors(&mut cells);
            cells
        };
        let mut without = painter(true);
        without.graphics = None;
        assert_eq!(kept(&mut without, Look::Paper), cells);
        let mut painter = painter(true);
        painter.graphics.as_mut().unwrap().terminal.own = light;
        assert_eq!(kept(&mut painter, Look::Terminal), cells);
        for look in [Look::Paper, Look::RacingGreen] {
            for settling in [false, true] {
                if settling {
                    painter.resized();
                }
                let seen = kept(&mut painter, look);
                let colors: Vec<_> = seen.content.iter().map(|cell| (cell.fg, cell.bg)).collect();
                let (text, page) = (Color::Rgb(1, 2, 3), Color::Rgb(250, 251, 252));
                let own = (text, page);
                let yellow = (Color::Reset, Color::Yellow);
                assert_eq!(colors, [own, (Color::Yellow, page), yellow, own]);
            }
        }
    }

    #[test]
    fn a_reconnect_draws_the_images_again_in_the_next_frame() {
        let paper = theme(Look::Paper);
        let area = Rect::new(0, 0, 20, 5);
        let (cells, color) = (Buffer::empty(area), Color::Rgb(1, 2, 3));
        let marks = vec![Mark::Dot {
            at: (0.5, 0.5),
            color,
        }];
        let plot = [Underlay::Plot { area, marks }];
        let mut painter = painter(true);
        let mut sent = Vec::new();
        for _ in 0..2 {
            painter.moved();
            assert_eq!(painter.begin(&paper), Tier::Rich);
            let scene = painter.compose(&cells, &paper, &plot);
            sent.push(painter.graphics.as_mut().unwrap().frame(scene, None));
        }
        let mut screen = Model::new(20, 5);
        screen.feed(&sent[0]);
        let first = screen.looks();
        screen.lose_images();
        screen.feed(&sent[1]);
        assert!(!first.is_empty() && screen.looks() == first);
        assert_eq!(screen.image_count(), 1);
        painter.resized();
        painter.moved();
        assert_eq!(painter.begin(&paper), Tier::Standard, "still settling");
    }
}
