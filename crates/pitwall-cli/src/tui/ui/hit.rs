use std::collections::HashMap;

use ratatui::layout::{Position, Rect};

use crate::tui::actions::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEdit {
    Focus,
    Insert(char),
    Backspace,
    Word,
    Clear,
    Submit,
}

impl TextEdit {
    pub fn apply(self, text: &mut String) {
        match self {
            Self::Insert(c) => text.push(c),
            Self::Backspace => {
                text.pop();
            }
            Self::Word => {
                let kept = text
                    .trim_end()
                    .trim_end_matches(|c: char| !c.is_whitespace());
                text.truncate(kept.len());
            }
            Self::Clear => text.clear(),
            Self::Focus | Self::Submit => {}
        }
    }
}

pub type OnEdit = fn(TextEdit) -> Action;

#[derive(Clone, Debug)]
pub struct Target {
    pub rect: Rect,
    pub action: Action,
    pub edit: Option<OnEdit>,
    pub home: Option<(u16, u16)>,
    focusable: bool,
}

#[derive(Default)]
pub struct HitMap {
    targets: Vec<Target>,
    wheels: Vec<(Rect, &'static str)>,
    floor: usize,
    wheel_floor: usize,
    pub preferred: Option<Action>,
    pub(crate) quiet: bool,
}

impl HitMap {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn push(&mut self, rect: Rect, action: Action, edit: Option<OnEdit>, focusable: bool) {
        self.targets.push(Target {
            rect,
            action,
            edit,
            home: None,
            focusable,
        });
    }

    pub fn press(&mut self, rect: Rect, action: Action) {
        self.push(rect, action, None, true);
    }

    pub fn edit(&mut self, rect: Rect, on_edit: OnEdit) {
        self.push(rect, on_edit(TextEdit::Focus), Some(on_edit), true);
    }

    pub fn backdrop(&mut self, rect: Rect, action: Action) {
        self.push(rect, action, None, false);
    }

    pub fn wheel(&mut self, rect: Rect, id: &'static str) {
        self.wheels.push((rect, id));
    }

    pub fn block(&mut self) {
        self.floor = self.targets.len();
        self.wheel_floor = self.wheels.len();
        self.preferred = None;
    }

    fn live(&self) -> &[Target] {
        &self.targets[self.floor..]
    }

    pub fn at(&self, x: u16, y: u16) -> Option<&Target> {
        let point = Position::new(x, y);
        self.live().iter().rev().find(|t| t.rect.contains(point))
    }

    pub fn wheel_at(&self, x: u16, y: u16) -> Option<&'static str> {
        let point = Position::new(x, y);
        self.wheels[self.wheel_floor..]
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(point))
            .map(|(_, id)| *id)
    }

    pub fn list(&self, page: &str) -> Option<(u16, &'static str)> {
        let mut lists = self.wheels[self.wheel_floor..].iter();
        let (rect, id) = lists.find(|(_, id)| *id != page)?;
        Some((rect.height, id))
    }

    pub fn find(&self, action: &Action) -> Option<&Target> {
        self.live().iter().find(|t| &t.action == action)
    }

    pub fn shown(&self, action: &Action) -> bool {
        let seen = |t: &&Target| &t.action == action && t.focusable && !t.rect.is_empty();
        self.live().iter().any(|t| seen(&t))
    }

    pub fn field(&self) -> Option<OnEdit> {
        self.live().iter().find_map(|t| t.edit)
    }

    pub fn order(&self) -> Vec<&Action> {
        let mut order: Vec<&Action> = Vec::new();
        for target in self.live().iter().filter(|t| t.focusable) {
            if !order.contains(&&target.action) {
                order.push(&target.action);
            }
        }
        order
    }

    pub fn step(&self, current: Option<&Action>, forward: bool) -> Option<Action> {
        let order = self.order();
        let at = current.and_then(|c| order.iter().position(|a| *a == c));
        let next = match (at, forward) {
            (Some(i), true) => (i + 1) % order.len(),
            (Some(i), false) => (i + order.len() - 1) % order.len(),
            (None, _) if self.preferred.is_some() => return self.preferred.clone(),
            (None, true) => 0,
            (None, false) => order.len().checked_sub(1)?,
        };
        order.get(next).map(|a| (*a).clone())
    }

    pub fn place(&mut self, from: (usize, usize), body: Rect, scroll: u16) {
        let shift = |rect: Rect| {
            let top = i32::from(rect.y) - i32::from(scroll);
            let bottom = top + i32::from(rect.height);
            let (top, bottom) = (top.max(0), bottom.min(i32::from(body.height)));
            let rows = u16::try_from(bottom - top).unwrap_or(0);
            let shifted = Rect {
                x: body.x + rect.x,
                y: body.y + u16::try_from(top).unwrap_or(0),
                width: if rows == 0 { 0 } else { rect.width },
                height: rows,
            };
            shifted.intersection(body)
        };
        for target in self.targets[from.0..]
            .iter_mut()
            .filter(|t| !t.rect.is_empty())
        {
            target.home = Some((target.rect.y, target.rect.height));
            target.rect = shift(target.rect);
        }
        for (rect, _) in &mut self.wheels[from.1..] {
            *rect = shift(*rect);
        }
    }

    pub fn mark(&self) -> (usize, usize) {
        (self.targets.len(), self.wheels.len())
    }

    #[cfg(test)]
    pub fn targets(&self) -> &[Target] {
        self.live()
    }
}

#[derive(Debug, Default)]
pub struct Pointer {
    pub hover: Option<Action>,
    pub focus: Option<Action>,
    pub pressed: Option<Action>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Touch {
    pub hover: bool,
    pub focus: bool,
    pub pressed: bool,
}

impl Pointer {
    pub fn touch(&self, action: &Action) -> Touch {
        let on = |slot: &Option<Action>| slot.as_ref() == Some(action);
        Touch {
            hover: on(&self.hover),
            focus: on(&self.focus),
            pressed: on(&self.pressed),
        }
    }
}

#[derive(Debug, Default)]
pub struct Memory {
    scroll: HashMap<&'static str, usize>,
    pub reveal: bool,
}

impl Memory {
    pub fn scroll(&self, id: &'static str) -> usize {
        self.scroll.get(id).copied().unwrap_or(0)
    }

    pub fn set_scroll(&mut self, id: &'static str, offset: usize) {
        self.scroll.insert(id, offset);
    }

    pub fn wheel(&mut self, id: &'static str, rows: isize) {
        let offset = self.scroll(id).saturating_add_signed(rows);
        self.set_scroll(id, offset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::screens::View;

    fn go(view: View) -> Action {
        Action::Go(view)
    }

    fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
        Rect::new(x, y, width, height)
    }

    #[test]
    fn the_topmost_target_wins_and_a_miss_is_none() {
        let mut hits = HitMap::default();
        hits.press(rect(0, 0, 20, 3), go(View::Machine));
        hits.press(rect(12, 1, 6, 1), go(View::Agents));
        assert_eq!(hits.at(13, 1).map(|t| &t.action), Some(&go(View::Agents)));
        assert_eq!(hits.at(2, 1).map(|t| &t.action), Some(&go(View::Machine)));
        assert!(hits.at(30, 1).is_none());
    }

    #[test]
    fn focus_steps_in_draw_order_wraps_and_skips_repeats() {
        let mut hits = HitMap::default();
        hits.press(rect(0, 0, 9, 1), go(View::Machine));
        hits.press(rect(0, 1, 9, 3), go(View::Agents));
        hits.press(rect(2, 2, 5, 1), go(View::Agents));
        hits.press(rect(0, 5, 9, 1), go(View::Limits));
        assert_eq!(hits.step(None, true), Some(go(View::Machine)));
        assert_eq!(hits.step(None, false), Some(go(View::Limits)));
        let agents = go(View::Agents);
        assert_eq!(hits.step(Some(&agents), true), Some(go(View::Limits)));
        assert_eq!(
            hits.step(Some(&go(View::Limits)), true),
            Some(go(View::Machine))
        );
        assert_eq!(
            hits.step(Some(&go(View::Activity)), true),
            Some(go(View::Machine))
        );
        hits.preferred = Some(go(View::Limits));
        assert_eq!(hits.step(None, true), Some(go(View::Limits)));
    }

    #[test]
    fn a_scrolled_page_moves_its_targets_and_hides_what_left_the_screen() {
        let mut hits = HitMap::default();
        hits.press(rect(0, 0, 9, 1), go(View::Machine));
        let from = hits.mark();
        hits.press(rect(2, 4, 10, 3), go(View::Agents));
        hits.press(rect(2, 30, 10, 1), go(View::Limits));
        hits.place(from, rect(0, 2, 80, 20), 5);
        assert_eq!(hits.targets()[0].rect, rect(0, 0, 9, 1));
        assert_eq!(hits.targets()[1].rect, rect(2, 2, 10, 2), "cut at the top");
        assert_eq!(hits.targets()[1].home, Some((4, 3)));
        assert!(hits.targets()[2].rect.is_empty());
        assert!(hits.at(3, 21).is_none());
        assert_eq!(hits.order().len(), 3, "still reachable by key");
    }
}
