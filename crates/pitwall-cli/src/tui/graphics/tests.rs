use super::encode::Format;
use super::model::Model;
use super::probe::{Habits, UNTOLD};
use super::scene::{Card, Meter};
use super::*;
use crate::tui::ui::Corner;

const INK: Rgb = Rgb(241, 236, 220);
const MINT: Rgb = Rgb(134, 217, 171);
const PAGE: Rgb = Rgb(14, 26, 22);

impl Graphics {
    fn drawn(&mut self, scene: Scene) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.changes(scene, &mut bytes);
        bytes
    }
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u16) -> u16 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % u64::from(below.max(1))) as u16
    }

    fn area(&mut self, screen: Rect) -> Rect {
        let (x, y) = (self.roll(screen.width), self.roll(screen.height));
        Rect::new(x, y, 1 + self.roll(40), 1 + self.roll(12))
    }

    fn fraction(&mut self) -> f32 {
        f32::from(self.roll(101)) / 100.0
    }

    fn fill(&mut self, scene: &mut Scene, screen: Rect) {
        for _ in 0..self.roll(12) {
            let area = self.area(screen);
            match self.roll(6) {
                0 | 1 => scene.card(Card {
                    area,
                    fill: MINT,
                    outside: PAGE,
                    border: (self.roll(2) == 0).then_some(INK),
                    corner: [Corner::Card, Corner::Button, Corner::Pill][usize::from(self.roll(3))],
                }),
                2 => scene.meter(Meter {
                    area,
                    fraction: self.fraction(),
                    color: MINT,
                    track: Some(PAGE),
                    tick: None,
                    thick: 0.4,
                }),
                3 => {
                    let points = (0..4).map(|x| (x as f32 / 3.0, self.fraction())).collect();
                    scene.plot(
                        area,
                        vec![Mark::Area {
                            points,
                            color: MINT,
                        }],
                    );
                }
                4 => {
                    scene.headline(
                        area,
                        ["Hot", "Tight", "Two agents"][usize::from(self.roll(3))],
                        INK,
                    );
                }
                _ => scene.cover(area),
            }
        }
    }
}

fn graphics(habits: Habits) -> Graphics {
    Graphics::new(Terminal {
        cell: (3, 6),
        format: Format::Png,
        habits,
        own: UNTOLD,
    })
}

const KEEPS: Habits = Habits {
    under_text: true,
    survives_text: true,
};
const DROPS: Habits = Habits {
    under_text: false,
    survives_text: false,
};

fn from_scratch(mut dice: Dice, screen: Rect, terminal: Terminal) -> Model {
    let mut fresh = Graphics::new(terminal);
    let mut scene = fresh.scene(screen).unwrap();
    dice.fill(&mut scene, screen);
    let mut model = Model::new(screen.width, screen.height);
    model.feed(&fresh.drawn(scene));
    model
}

#[test]
fn nothing_stale_remains_after_any_mix_of_frames_and_resizes() {
    for (seed, habits, loses_images) in [
        (7, KEEPS, false),
        (8, KEEPS, true),
        (9, DROPS, true),
        (10, DROPS, false),
    ] {
        let mut dice = Dice(seed);
        let mut graphics = graphics(habits);
        let mut screen = Rect::new(0, 0, 80, 24);
        let mut model = Model::new(screen.width, screen.height);
        let mut picture = 1;
        for step in 0..120 {
            if dice.roll(3) == 0 {
                if dice.roll(3) > 0 {
                    screen = Rect::new(0, 0, 12 + dice.roll(200), 5 + dice.roll(80));
                }
                let cell = (2 + dice.roll(4), 4 + dice.roll(8));
                model.size = (screen.width.into(), screen.height.into());
                if loses_images {
                    model.lose_images();
                }
                graphics.resized_to(Some(cell), Instant::now());
                assert!(
                    graphics.scene(screen).is_none(),
                    "images before the size settled"
                );
                model.feed(&graphics.drawn(Scene::new(Rect::ZERO, false, (0, 0))));
                assert!(model.looks().is_empty(), "a stale image during a resize");
                assert_eq!(model.image_count(), 0);
                graphics.unsettled_until = None;
            }
            if !habits.survives_text {
                for _ in 0..20 {
                    model.write_text(
                        dice.roll(screen.width).into(),
                        dice.roll(screen.height).into(),
                    );
                }
            }
            if dice.roll(2) == 0 {
                picture = dice.0;
            }
            let expected = from_scratch(Dice(picture), screen, graphics.terminal);
            let mut scene = graphics.scene(screen).unwrap();
            Dice(picture).fill(&mut scene, screen);
            model.feed(&graphics.drawn(scene));
            assert_eq!(model.looks(), expected.looks(), "seed {seed}, step {step}");
            assert_eq!(model.image_count(), expected.image_count());
            assert!(
                model.highest_id() <= 24,
                "image numbers must not grow without end"
            );
        }
    }
}

#[test]
fn an_unchanged_frame_sends_nothing() {
    let screen = Rect::new(0, 0, 80, 24);
    let mut graphics = graphics(KEEPS);
    let mut frame = || {
        let mut scene = graphics.scene(screen).unwrap();
        Dice(3).fill(&mut scene, screen);
        graphics.drawn(scene).len()
    };
    assert!(frame() > 0);
    assert_eq!(frame(), 0);
}

#[test]
fn a_change_too_small_to_see_sends_nothing_and_a_visible_one_replaces_the_image() {
    let screen = Rect::new(0, 0, 80, 24);
    let mut graphics = graphics(KEEPS);
    let mut frame = |height| {
        let mut scene = graphics.scene(screen).unwrap();
        let line = Mark::Line {
            points: vec![(0.0, height), (1.0, height)],
            color: MINT,
            dashed: false,
        };
        scene.plot(Rect::new(5, 5, 20, 4), vec![line]);
        graphics.drawn(scene)
    };
    let mut model = Model::new(80, 24);
    model.feed(&frame(0.5));
    assert!(frame(0.500_01).is_empty());
    assert!(frame(0.500_01).is_empty());
    model.feed(&frame(0.9));
    assert_eq!(model.depths().len(), 1);
}

#[test]
fn images_that_look_the_same_are_sent_once_and_stay_until_the_last_is_gone() {
    let screen = Rect::new(0, 0, 80, 24);
    let mut graphics = graphics(KEEPS);
    let mut model = Model::new(80, 24);
    let mut frame = |heights: &[f32]| {
        let mut scene = graphics.scene(screen).unwrap();
        for (row, at) in (0..).step_by(5).zip(heights) {
            let dot = Mark::Dot {
                at: (0.5, *at),
                color: MINT,
            };
            scene.plot(Rect::new(5, row, 20, 4), vec![dot]);
        }
        let bytes = graphics.drawn(scene);
        model.feed(&bytes);
        let uploads = String::from_utf8_lossy(&bytes).matches("a=t").count();
        (uploads, model.depths().len())
    };
    assert_eq!(frame(&[0.5, 0.500_01]), (1, 2));
    assert_eq!(frame(&[0.5]), (0, 1));
    assert_eq!(frame(&[0.500_01, 0.9]), (1, 2));
}

#[test]
fn the_background_follows_the_theme_and_goes_back_to_the_users() {
    let mut graphics = graphics(KEEPS);
    assert_eq!(
        graphics.repaint_page(Some(PAGE)),
        b"\x1b]11;rgb:0e/1a/16\x1b\\"
    );
    assert!(graphics.repaint_page(Some(PAGE)).is_empty());
    assert_eq!(
        graphics.repaint_page(Some(INK)),
        b"\x1b]11;rgb:f1/ec/dc\x1b\\"
    );
    assert_eq!(graphics.repaint_page(None), b"\x1b]111\x1b\\");
    assert!(graphics.repaint_page(None).is_empty());
}

#[test]
fn images_wait_until_the_size_has_settled() {
    let screen = Rect::new(0, 0, 80, 24);
    let mut graphics = graphics(KEEPS);
    let start = Instant::now();
    assert_eq!(graphics.wait(), None);
    graphics.resized_to(None, start);
    graphics.resized_to(None, start + SETTLE / 2);
    assert!(graphics.scene_at(screen, start + SETTLE).is_none());
    assert!(graphics.wait().is_some(), "the caller must come back");
    assert!(graphics.scene_at(screen, start + SETTLE * 2).is_some());
    assert_eq!(graphics.wait(), None);
    assert_eq!(graphics.terminal.cell, (3, 6));
}

#[test]
fn pictures_go_where_the_terminal_can_show_them_and_the_cursor_goes_back() {
    let screen = Rect::new(0, 0, 132, 40);
    for (habits, z) in [(KEEPS, -1), (DROPS, 0)] {
        let mut graphics = graphics(habits);
        let mut scene = graphics.scene(screen).unwrap();
        busy_screen(&mut scene, screen, 0);
        let bytes = graphics.drawn(scene);
        let mut model = Model::new(132, 40);
        model.feed(&bytes);
        assert!(model.depths().iter().all(|depth| *depth == z));
        assert!(bytes.starts_with(b"\x1b7") && bytes.ends_with(b"\x1b8"));
    }
}

#[test]
fn nothing_is_drawn_after_the_screen_was_cleared_for_an_exit() {
    let screen = Rect::new(0, 0, 132, 40);
    let mut graphics = graphics(KEEPS);
    ACTIVE.store(true, Ordering::SeqCst);
    let mut frame = |tick| {
        let mut scene = graphics.scene(screen).unwrap();
        busy_screen(&mut scene, screen, tick);
        let mut out = Vec::new();
        graphics.present(Some(scene), Some(PAGE), &mut out).unwrap();
        out
    };
    assert!(frame(1).starts_with(b"\x1b]11;rgb:0e/1a/16"));
    let mut cleared = Vec::new();
    clear_on(&mut cleared);
    assert_eq!(cleared, [wire::CLEAR, wire::RESET_BACKGROUND].concat());
    assert!(frame(2).is_empty());
    clear_on(&mut cleared);
    assert_eq!(
        cleared.len(),
        wire::CLEAR.len() + wire::RESET_BACKGROUND.len()
    );
}

fn busy_screen(scene: &mut Scene, screen: Rect, tick: usize) {
    let wave = |x: usize| 0.5 + 0.4 * ((x + tick) as f32 / 5.0).sin();
    let main = screen.width * 2 / 3;
    let box_at = |area, corner, border| Card {
        area,
        fill: PAGE,
        outside: MINT,
        border,
        corner,
    };
    let (top, half) = (7, (screen.height - 12) / 2);
    scene.headline(Rect::new(2, 4, 100, 2), "Memory is getting tight", INK);
    scene.card(box_at(
        Rect::new(2, top, main - 4, half),
        Corner::Card,
        Some(INK),
    ));
    scene.card(box_at(
        Rect::new(2, top + half + 1, main - 4, half),
        Corner::Card,
        None,
    ));
    scene.card(box_at(
        Rect::new(main, top, screen.width - main - 2, half * 2 + 1),
        Corner::Card,
        None,
    ));
    for at in 0..8 {
        scene.card(box_at(
            Rect::new(12 + at * 14, 1, 12, 1),
            Corner::Button,
            None,
        ));
    }
    for at in 0..20 {
        let column = if at % 2 == 0 { 20 } else { main + 4 };
        scene.meter(Meter {
            area: Rect::new(column, top + 1 + at, screen.width / 6, 1),
            fraction: wave(usize::from(at) * 7),
            color: MINT,
            track: Some(INK),
            tick: None,
            thick: 0.4,
        });
    }
    let points: Vec<_> = (0..240).map(|x| (x as f32 / 239.0, wave(x))).collect();
    let plot = Rect::new(8, top + half + 4, main / 2, half - 8);
    scene.plot(
        plot,
        vec![
            Mark::Area {
                points: points.clone(),
                color: MINT,
            },
            Mark::Line {
                points: points.clone(),
                color: MINT,
                dashed: false,
            },
            Mark::Dot {
                at: points[239],
                color: MINT,
            },
        ],
    );
}
