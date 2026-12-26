use ratatui::layout::Rect;
use ratatui::style::Color;

use crate::tui::graphics::Mark;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tier {
    #[default]
    Standard,
    Rich,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Corner {
    Card,
    Button,
    Pill,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Underlay {
    Box {
        area: Rect,
        fill: Color,
        outside: Color,
        border: Option<Color>,
        corner: Corner,
    },
    Meter {
        area: Rect,
        fraction: f32,
        colour: Color,
        track: Option<Color>,
        tick: Option<f32>,
        thick: f32,
    },
    Plot {
        area: Rect,
        marks: Vec<Mark>,
    },
    Headline {
        area: Rect,
        text: String,
        colour: Color,
    },
    Cover {
        area: Rect,
    },
    Page {
        area: Rect,
        scroll: u16,
        under: Vec<Underlay>,
    },
}
