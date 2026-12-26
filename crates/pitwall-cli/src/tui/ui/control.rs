use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::hit::OnEdit;
use super::{Corner, Fill, Mark, Tone, Ui, Underlay, layout, text};
use crate::tui::actions::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Main,
    Plain,
    Chosen,
    Danger,
    Link,
}

pub struct Tab<'t> {
    pub label: &'t str,
    pub badge: Option<usize>,
    pub action: Action,
}

pub fn tabs_width(tabs: &[Tab]) -> u16 {
    let count = u16::try_from(tabs.len()).unwrap_or(u16::MAX);
    let badge = |tab: &Tab| tab.badge.filter(|n| *n > 0).map(|n| format!(" {n} "));
    let badges: u16 = tabs
        .iter()
        .filter_map(badge)
        .map(|b| text::width(&b) + 1)
        .sum();
    let labels: u16 = tabs.iter().map(|tab| text::width(tab.label)).sum();
    labels + badges + count * 2 + count.saturating_sub(1)
}

impl Ui<'_> {
    fn chosen(&self) -> Style {
        let theme = self.theme;
        let bold = Modifier::BOLD;
        match (theme.pen(Tone::Mint).fg, theme.fill(Fill::Page).bg) {
            (None, _) => theme
                .fill(Fill::Raised)
                .add_modifier(bold | Modifier::UNDERLINED),
            (Some(mint), Some(page)) if page != Color::Reset => {
                Style::new().bg(mint).fg(page).add_modifier(bold)
            }
            (Some(mint), _) => Style::new()
                .bg(mint)
                .fg(Color::Black)
                .add_modifier(bold)
                .remove_modifier(Modifier::REVERSED),
        }
    }

    fn pill(&mut self, area: Rect, fill: Style, outside: Color, corner: Corner) {
        self.under.push(Underlay::Box {
            area,
            fill: fill.bg.unwrap_or(Color::Reset),
            outside,
            border: None,
            corner,
        });
    }

    fn label(&mut self, area: Rect, label: &str, style: Style) -> bool {
        let fitted = text::fit(label, area.width);
        let width = text::width(&fitted);
        let x = area.x + (area.width - width) / 2;
        self.put(x, area.y + area.height / 2, &fitted, style);
        fitted == text::clean(label)
    }

    pub fn button(&mut self, area: Rect, label: &str, kind: Kind, action: Action) {
        let area = self.clip(area);
        if area.is_empty() {
            return;
        }
        let touch = self.shows(&action);
        let fits = if kind == Kind::Link {
            let fitted = text::fit(label, area.width);
            let mut style = self.theme.pen(Tone::Sky);
            if touch.hover || touch.focus {
                style = style.add_modifier(Modifier::UNDERLINED | Modifier::BOLD);
                let under = self.buf[area.as_position()].modifier;
                if self.theme.mono() && under.contains(Modifier::REVERSED) {
                    style = style.remove_modifier(Modifier::REVERSED);
                } else if self.theme.mono() {
                    style = style.add_modifier(Modifier::REVERSED);
                }
            }
            self.put(area.x, area.y, &fitted, style);
            fitted == text::clean(label)
        } else {
            let fill = match kind {
                Kind::Main => Fill::Flag,
                Kind::Danger => Fill::Danger,
                _ if touch.hover || touch.pressed => Fill::Hover,
                _ => Fill::Raised,
            };
            let outside = self.bg_at(area.x, area.y);
            self.fill(area, fill);
            let mut style = match kind {
                Kind::Chosen => self.chosen(),
                _ => self.theme.fill(fill),
            };
            self.buf.set_style(area, style);
            if touch.hover {
                style = style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            }
            self.pill(area, style, outside, Corner::Button);
            let fits = self.label(area, label, style);
            match (touch.focus, kind) {
                (false, _) => {}
                (true, Kind::Plain) => self.ring(area),
                (true, _) => self.ring_inside(area, style.fg.unwrap_or(Color::Reset)),
            }
            fits
        };
        self.marks.push(Mark::Button { area, fits });
        self.hits.press(area, action);
    }

    pub fn button_off(&mut self, area: Rect, label: &str) {
        let area = self.clip(area);
        self.fill(area, Fill::Track);
        let style = self.theme.pen(Tone::Mute);
        let fits = area.is_empty() || self.label(area, label, style);
        self.marks.push(Mark::Button { area, fits });
    }

    fn pills(
        &mut self,
        area: Rect,
        (tabs, like): (&[Tab], &[Tab]),
        active: Option<usize>,
        chips: bool,
    ) -> u16 {
        let count = u16::try_from(tabs.len()).unwrap_or(u16::MAX);
        let badge = |tab: &Tab| tab.badge.filter(|n| *n > 0).map(|n| format!(" {n} "));
        let badges: u16 = like
            .iter()
            .filter_map(badge)
            .map(|b| text::width(&b) + 1)
            .sum();
        let labels: u16 = like.iter().map(|tab| text::width(tab.label)).sum();
        let needs = |pad: u16| labels + badges + count * 2 * pad + count.saturating_sub(1);
        let pad = if chips {
            1 + u16::from(area.width >= 50)
        } else {
            1 + u16::from(needs(2) + 2 * count <= area.width)
        };
        let room = area.width.saturating_sub(needs(pad) - labels);
        let cap = if chips {
            area.width.saturating_sub(2 * pad + 2)
        } else {
            room / count.max(1)
        };
        let cap = if chips || needs(pad) > area.width {
            cap
        } else {
            u16::MAX
        };
        let (mut x, mut y) = (area.x, area.y);
        for (i, tab) in tabs.iter().enumerate() {
            let on = active == Some(i);
            let kept = like.get(i).and_then(badge);
            let kept = kept.map_or(0, |b| text::width(&b) + 1);
            let badge = badge(tab);
            let badge_width = badge.as_deref().map_or(0, |b| text::width(b) + 1);
            let mark = if chips && on { "✓ " } else { "" };
            let label = format!("{mark}{}", text::fit(tab.label, cap));
            let width = text::width(&label) + 2 * pad + badge_width;
            let slot = width - badge_width + kept;
            if chips && x > area.x && x + width > area.right() {
                (x, y) = (area.x, y + 2);
            }
            let pill = self
                .clip(Rect {
                    x,
                    y,
                    width,
                    height: 1,
                })
                .intersection(area);
            if pill.width < width {
                self.marks.push(Mark::Button {
                    area: pill,
                    fits: false,
                });
                break;
            }
            let touch = self.touch(&tab.action);
            let outside = self.bg_at(pill.x, pill.y);
            let (fill, pen) = match (on, touch.hover, chips) {
                (true, _, _) => (Some(Fill::Raised), Tone::Ink.bold()),
                (false, true, _) => (Some(Fill::Hover), Tone::Ink.into()),
                (false, false, true) => (Some(Fill::Raised), Tone::Mute.into()),
                (false, false, false) => (None, Tone::Mute.into()),
            };
            if let Some(fill) = fill {
                self.fill(pill, fill);
                self.pill(pill, self.theme.fill(fill), outside, Corner::Pill);
            }
            let mut style = self.theme.pen(pen);
            if on && self.theme.outlined() {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            self.put(pill.x + pad, y, &label, style);
            if let Some(badge) = &badge {
                let width = text::width(badge);
                let at = Rect::new(pill.right() - pad - width, y, width, 1);
                let flag = self.theme.fill(Fill::Flag);
                let behind = self.bg_at(at.x, at.y);
                self.put(at.x, at.y, badge, flag);
                self.pill(at, flag, behind, Corner::Pill);
            }
            if touch.focus {
                self.ring(pill);
            }
            self.marks.push(Mark::Button {
                area: pill,
                fits: true,
            });
            self.hits.press(pill, tab.action.clone());
            x += slot.max(width.saturating_sub(1)) + 1;
        }
        if chips {
            y + 1 - area.y
        } else {
            x.saturating_sub(area.x + 1)
        }
    }

    pub fn tabs(&mut self, area: Rect, tabs: &[Tab], active: Option<usize>) -> u16 {
        self.pills(area, (tabs, tabs), active, false)
    }

    pub fn tabs_like(&mut self, area: Rect, tabs: &[Tab], like: &[Tab], active: Option<usize>) {
        self.pills(area, (tabs, like), active, false);
    }

    pub fn chips(&mut self, area: Rect, chips: &[(&str, Action)], active: Option<usize>) -> u16 {
        let tabs: Vec<Tab> = chips
            .iter()
            .map(|(label, action)| Tab {
                label,
                badge: None,
                action: action.clone(),
            })
            .collect();
        self.pills(area, (&tabs, &tabs), active, true)
    }

    pub fn checkbox(&mut self, area: Rect, label: &str, checked: bool, action: Action) {
        let area = self.clip(area);
        let touch = self.touch(&action);
        let (row, pad) = (
            layout::row(area, area.height / 2),
            u16::from(area.width > 8),
        );
        let (box_at, rest) = layout::left(layout::left(row, pad).1, 3);
        let ticked = if self.theme.mono() { "[x]" } else { " ✓ " };
        if checked && !self.theme.mono() {
            self.fill(box_at, Fill::Flag);
        } else if !self.theme.mono() {
            self.fill(box_at, Fill::Track);
        }
        let mark = if checked {
            ticked
        } else if self.theme.mono() {
            "[ ]"
        } else {
            "   "
        };
        let style = if checked {
            self.theme.fill(Fill::Flag)
        } else {
            self.theme.fill(Fill::Track)
        };
        self.put(
            box_at.x,
            box_at.y,
            mark,
            if self.theme.mono() {
                Style::new()
            } else {
                style
            },
        );
        let pen = if touch.hover {
            Tone::Ink.bold()
        } else {
            Tone::Ink.into()
        };
        self.text(layout::left(rest, 2).1, label, pen);
        if touch.focus {
            self.ring(area);
        }
        self.hits.press(area, action);
    }

    pub fn text_field(&mut self, area: Rect, value: &str, placeholder: &str, on_edit: OnEdit) {
        let area = self.clip(area);
        if area.is_empty() {
            return;
        }
        let focus = self.touch(&on_edit(super::TextEdit::Focus)).focus;
        let outside = self.bg_at(area.x, area.y);
        self.fill(area, Fill::Raised);
        self.pill(area, self.theme.fill(Fill::Raised), outside, Corner::Button);
        let row = layout::left(layout::row(area, area.height / 2), 2).1;
        let row = layout::right(row, 2).0;
        let used = self.text(row, "/ ", Tone::Flag.bold());
        let rest = layout::left(row, used).1;
        let room = usize::from(rest.width.saturating_sub(1));
        let chars: Vec<char> = text::clean(value).chars().collect();
        let mut tail: String = chars.iter().collect();
        let mut skip = 0;
        while usize::from(text::width(&tail)) > room && skip < chars.len() {
            skip += 1;
            tail = chars[skip..].iter().collect();
        }
        let mut at = rest;
        if !value.is_empty() {
            at = layout::left(at, self.text(at, &tail, Tone::Ink)).1;
        }
        if focus {
            at = layout::left(at, self.text(at, "▏", Tone::Sky.bold())).1;
        }
        if value.is_empty() {
            self.text(at, placeholder, Tone::Mute);
        }
        self.hits.edit(area, on_edit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::screens::View;
    use crate::tui::ui::testing::{Bench, contrast};
    use crate::tui::ui::theme::{Depth, Look, Theme};
    use crate::tui::ui::{List, Mark, Size, Surface, TextEdit};

    fn go(view: View) -> Action {
        Action::Go(view)
    }

    #[test]
    fn a_button_centres_its_label_and_its_whole_area_is_the_target() {
        let mut bench = Bench::new(30, 5);
        let area = Rect::new(2, 1, 20, 3);
        let (marks, _) = bench.draw(Size::of(30, 5), |ui| {
            ui.button(area, "Go to it", Kind::Main, Action::Quit);
        });
        assert_eq!(bench.lines()[2], "        Go to it");
        assert_eq!(
            bench.buf[(2, 1)].bg,
            bench.theme.fill(Fill::Flag).bg.unwrap()
        );
        assert_eq!(bench.hits.at(2, 1).map(|t| &t.action), Some(&Action::Quit));
        assert_eq!(bench.hits.at(21, 3).map(|t| &t.action), Some(&Action::Quit));
        assert!(bench.hits.at(22, 3).is_none());
        assert_eq!(marks, [Mark::Button { area, fits: true }]);
        assert!(matches!(
            bench.under[0],
            Underlay::Box {
                corner: Corner::Button,
                ..
            }
        ));
    }

    #[test]
    fn a_label_too_long_for_its_button_is_cut_and_reported() {
        let mut bench = Bench::new(30, 3);
        let area = Rect::new(0, 0, 8, 1);
        let (marks, _) = bench.draw(Size::of(30, 3), |ui| {
            ui.button(area, "Stop 2 processes", Kind::Danger, Action::Quit);
        });
        assert_eq!(bench.lines()[0], "Stop 2 …");
        assert_eq!(marks, [Mark::Button { area, fits: false }]);
    }

    #[test]
    fn a_disabled_button_cannot_be_clicked_or_focused() {
        let mut bench = Bench::new(30, 3);
        bench.draw(Size::of(30, 3), |ui| {
            ui.button_off(Rect::new(0, 0, 20, 1), "Stop")
        });
        assert!(bench.hits.at(3, 0).is_none());
        assert!(bench.hits.order().is_empty());
    }

    #[test]
    fn tabs_show_a_badge_only_above_zero_and_fill_the_active_one() {
        let tabs = |waiting| {
            [
                Tab {
                    label: "Machine",
                    badge: None,
                    action: go(View::Machine),
                },
                Tab {
                    label: "Agents",
                    badge: Some(waiting),
                    action: go(View::Agents),
                },
            ]
        };
        let mut bench = Bench::new(60, 1);
        let area = Rect::new(0, 0, 60, 1);
        bench.draw(Size::of(60, 1), |ui| {
            ui.tabs(area, &tabs(2), Some(0));
        });
        assert_eq!(bench.lines()[0], "  Machine     Agents  2");
        assert_eq!(
            bench.buf[(0, 0)].bg,
            bench.theme.fill(Fill::Raised).bg.unwrap()
        );
        assert_eq!(
            bench.buf[(21, 0)].bg,
            bench.theme.fill(Fill::Flag).bg.unwrap()
        );
        assert_eq!(
            bench.hits.at(14, 0).map(|t| &t.action),
            Some(&go(View::Agents))
        );
        bench.draw(Size::of(60, 1), |ui| {
            ui.tabs(area, &tabs(0), Some(0));
        });
        assert_eq!(bench.lines()[0], "  Machine     Agents");
    }

    #[test]
    fn chips_tick_the_choice_and_wrap_when_the_row_is_full() {
        let chips = [
            ("Processor", go(View::Machine)),
            ("Memory", go(View::Agents)),
        ];
        let mut bench = Bench::new(60, 3);
        let mut rows = 0;
        bench.draw(Size::of(60, 3), |ui| {
            rows = ui.chips(Rect::new(0, 0, 60, 3), &chips, Some(1));
        });
        assert_eq!(
            (rows, bench.lines()[0].as_str()),
            (1, "  Processor     ✓ Memory")
        );
        let mut bench = Bench::new(20, 3);
        bench.draw(Size::of(20, 3), |ui| {
            rows = ui.chips(Rect::new(0, 0, 20, 3), &chips, Some(1));
        });
        assert_eq!(rows, 3);
        assert_eq!(bench.lines()[2], " ✓ Memory");
        assert_eq!(
            bench.hits.at(3, 2).map(|t| &t.action),
            Some(&go(View::Agents))
        );
    }

    #[test]
    fn a_checkbox_shows_its_tick_and_the_whole_row_toggles_it() {
        let mut bench = Bench::new(40, 1);
        let area = Rect::new(0, 0, 40, 1);
        bench.draw(Size::of(40, 1), |ui| {
            ui.checkbox(area, "Dev server", true, Action::Quit)
        });
        assert_eq!(bench.lines()[0], "  ✓   Dev server");
        assert_eq!(bench.hits.at(30, 0).map(|t| &t.action), Some(&Action::Quit));
        bench.draw(Size::of(40, 1), |ui| {
            ui.checkbox(area, "Dev server", false, Action::Quit)
        });
        assert_eq!(bench.lines()[0], "      Dev server");
    }

    type Draw = fn(&mut Ui, Rect);

    const BUTTONS: [(&str, Draw); 4] = [
        ("main", |ui, at| {
            ui.button(at, "Go", Kind::Main, Action::Quit)
        }),
        ("plain", |ui, at| {
            ui.button(at, "Go", Kind::Plain, Action::Quit)
        }),
        ("chosen", |ui, at| {
            ui.button(at, "Go", Kind::Chosen, Action::Quit)
        }),
        ("danger", |ui, at| {
            ui.button(at, "Go", Kind::Danger, Action::Quit)
        }),
    ];

    const OTHERS: [(&str, Draw); 5] = [
        ("chip", |ui, at| chip(ui, at, None)),
        ("chosen chip", |ui, at| chip(ui, at, Some(0))),
        ("checkbox", |ui, at| {
            ui.checkbox(at, "Go", true, Action::Quit)
        }),
        ("row", |ui, at| row(ui, at, None)),
        ("selected row", |ui, at| row(ui, at, Some(0))),
    ];

    fn chip(ui: &mut Ui, at: Rect, active: Option<usize>) {
        ui.chips(at, &[("Go", Action::Quit)], active);
    }

    fn row(ui: &mut Ui, at: Rect, selected: Option<usize>) {
        let list = List {
            id: "rows",
            row_height: 1,
            rows: vec![Action::Quit],
            selected,
        };
        ui.list(at, list);
    }

    fn focus_marks(
        bench: &mut Bench,
        on: Fill,
        hover: bool,
        draw: Draw,
    ) -> Vec<(Color, [Color; 2])> {
        bench.pointer.focus = Some(Action::Quit);
        bench.pointer.hover = hover.then_some(Action::Quit);
        bench.draw(Size::of(30, 5), |ui| {
            ui.fill(Rect::new(0, 0, 30, 5), on);
            draw(ui, Rect::new(4, 1, 20, 3));
        });
        let mut marks = Vec::new();
        for y in 0..5 {
            for x in 1..29 {
                let cell = &bench.buf[(x, y)];
                let beside = match cell.symbol() {
                    "▌" => x - 1,
                    "▐" => x + 1,
                    _ => continue,
                };
                marks.push((cell.fg, [cell.bg, bench.buf[(beside, y)].bg]));
            }
        }
        marks
    }

    #[test]
    fn the_focus_mark_stands_out_on_both_of_its_sides() {
        for (look, depth) in [
            (Look::RacingGreen, Depth::True),
            (Look::RacingGreen, Depth::Indexed),
            (Look::Paper, Depth::True),
            (Look::Paper, Depth::Indexed),
        ] {
            let mut bench = Bench::new(30, 5);
            bench.theme = Theme::new(look, depth);
            for (name, draw) in BUTTONS.into_iter().chain(OTHERS) {
                for on in [Fill::Page, Fill::Card, Fill::Raised] {
                    for hover in [false, true] {
                        let what = format!("{look:?} {depth:?} {name} on {on:?}, hover {hover}");
                        let marks = focus_marks(&mut bench, on, hover, draw);
                        assert!(marks.len() >= 2, "{what} shows its focus");
                        for (mark, touching) in marks {
                            for under in touching {
                                let contrast = contrast(mark, under);
                                assert!(contrast >= 3.0, "{what}: {contrast:.2}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_second_control_for_one_action_does_not_look_focused_as_well() {
        let alone: Draw = |ui, at| {
            ui.button(Rect { width: 8, ..at }, "Go", Kind::Main, Action::Quit);
        };
        let twice: Draw = |ui, at| {
            ui.button(Rect { width: 8, ..at }, "Go", Kind::Main, Action::Quit);
            let again = Rect::new(at.x + 10, at.y, 8, at.height);
            ui.quietly(|ui| ui.button(again, "Go", Kind::Link, Action::Quit));
        };
        for (look, depth) in [
            (Look::RacingGreen, Depth::True),
            (Look::Terminal, Depth::Mono),
        ] {
            let mut bench = Bench::new(30, 5);
            bench.theme = Theme::new(look, depth);
            let one = focus_marks(&mut bench, Fill::Card, false, alone).len();
            assert!(one >= 1, "{look:?}");
            let both = focus_marks(&mut bench, Fill::Card, false, twice).len();
            assert_eq!(both, one, "{look:?}");
            let unmarked: Draw = |ui, at| {
                ui.button(Rect { width: 8, ..at }, "Go", Kind::Main, Action::Quit);
                let again = Rect::new(at.x + 10, at.y, 8, at.height);
                ui.button(again, "Go", Kind::Main, Action::Quit);
            };
            let first = focus_marks(&mut bench, Fill::Card, false, unmarked).len();
            assert_eq!(first, one, "{look:?}: the first of two shows it");
            let quit = bench.hits.at(15, 2).map(|t| t.action.clone());
            assert_eq!(quit, Some(Action::Quit), "the quiet one is still pressed");
        }
    }

    #[test]
    fn without_colour_a_focused_link_and_card_differ_from_the_rest() {
        let mut bench = Bench::new(30, 5);
        bench.theme = Theme::new(Look::Terminal, Depth::Mono);
        let link: Draw = |ui, at| ui.button(at, "Go", Kind::Link, Action::Quit);
        for on in [Fill::Card, Fill::Raised] {
            focus_marks(&mut bench, on, false, link);
            let reversed = |x| bench.buf[(x, 1)].modifier.contains(Modifier::REVERSED);
            assert_ne!(reversed(4), reversed(10), "a link on {on:?}");
        }
        let card: Draw = |ui, at| {
            ui.card(at, Surface::Card);
            ui.target(at, Action::Quit);
        };
        focus_marks(&mut bench, Fill::Page, false, card);
        assert_eq!(bench.buf[(4, 2)].symbol(), "▌");
        assert!(!bench.buf[(4, 2)].modifier.contains(Modifier::DIM));
        assert!(bench.buf[(10, 1)].modifier.contains(Modifier::DIM));
    }

    fn typed(edit: TextEdit) -> Action {
        match edit {
            TextEdit::Focus => Action::Nothing,
            _ => Action::Quit,
        }
    }

    #[test]
    fn a_text_field_shows_a_hint_when_empty_and_the_end_of_long_text() {
        let mut bench = Bench::new(20, 1);
        let area = Rect::new(0, 0, 20, 1);
        bench.draw(Size::of(20, 1), |ui| {
            ui.text_field(area, "", "Find an app", typed)
        });
        assert_eq!(bench.lines()[0], "  / Find an app");
        assert!(
            bench
                .hits
                .at(5, 0)
                .is_some_and(|target| target.edit.is_some())
        );
        bench.pointer.focus = Some(Action::Nothing);
        let long = "a very long thing to look for";
        bench.draw(Size::of(20, 1), |ui| {
            ui.text_field(area, long, "Find an app", typed)
        });
        assert_eq!(bench.lines()[0], "  / g to look for▏");
    }
}
