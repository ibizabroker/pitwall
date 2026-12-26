use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    RacingGreen,
    Paper,
    Terminal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    True,
    Indexed,
    Basic,
    Mono,
}

impl Depth {
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Self {
        let set = |name: &str| var(name).filter(|value| !value.is_empty());
        if set("NO_COLOR").is_some() {
            return Self::Mono;
        }
        let term = set("TERM").unwrap_or_default();
        match set("COLORTERM").as_deref() {
            Some("truecolor" | "24bit") => Self::True,
            _ if term.contains("256color") => Self::Indexed,
            _ => Self::Basic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Ink,
    Mute,
    Flag,
    Red,
    Sky,
    Mint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pen {
    pub tone: Tone,
    pub bold: bool,
}

impl Tone {
    pub fn bold(self) -> Pen {
        Pen {
            tone: self,
            bold: true,
        }
    }
}

impl From<Tone> for Pen {
    fn from(tone: Tone) -> Self {
        Pen { tone, bold: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fill {
    Page,
    Card,
    Raised,
    Hover,
    Flag,
    Danger,
    Track,
}

struct Palette {
    bg: u32,
    card: u32,
    raised: u32,
    hover: u32,
    line: u32,
    ink: u32,
    mute: u32,
    flag: u32,
    flag_text: u32,
    flag_block: u32,
    flag_soft: f32,
    on_flag: u32,
    red: u32,
    on_red: u32,
    sky: u32,
    mint: u32,
    track: u32,
}

const GREEN: Palette = Palette {
    bg: 0x0e1a16,
    card: 0x15261f,
    raised: 0x20382e,
    hover: 0x2a453a,
    line: 0x2f4c40,
    ink: 0xf1ecdc,
    mute: 0xa3b5aa,
    flag: 0xf4d35e,
    flag_text: 0xf4d35e,
    flag_block: 0xf4d35e,
    flag_soft: 0.7,
    on_flag: 0x1b1a0c,
    red: 0xff8a75,
    on_red: 0x2a0d07,
    sky: 0x8cc7e8,
    mint: 0x86d9ab,
    track: 0x2a4438,
};

const PAPER: Palette = Palette {
    bg: 0xf3f1ea,
    card: 0xffffff,
    raised: 0xe4e9e2,
    hover: 0xd6ddd5,
    line: 0xc5cec6,
    ink: 0x17241e,
    mute: 0x53635a,
    flag: 0xf4d35e,
    flag_text: 0x735300,
    flag_block: 0xb07d00,
    flag_soft: 0.5,
    on_flag: 0x1b1a0c,
    red: 0xb32f1f,
    on_red: 0xffffff,
    sky: 0x1b648c,
    mint: 0x1c6b43,
    track: 0xd9dfd8,
};

impl Palette {
    fn tone(&self, tone: Tone) -> u32 {
        match tone {
            Tone::Ink => self.ink,
            Tone::Mute => self.mute,
            Tone::Flag => self.flag_text,
            Tone::Red => self.red,
            Tone::Sky => self.sky,
            Tone::Mint => self.mint,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    look: Look,
    depth: Depth,
}

impl Theme {
    pub fn new(look: Look, depth: Depth) -> Self {
        let look = match depth {
            Depth::Basic | Depth::Mono => Look::Terminal,
            Depth::True | Depth::Indexed => look,
        };
        Self { look, depth }
    }

    pub fn depth(&self) -> Depth {
        self.depth
    }

    pub fn outlined(&self) -> bool {
        self.look == Look::Terminal
    }

    pub fn mono(&self) -> bool {
        self.depth == Depth::Mono
    }

    fn palette(&self) -> Option<&'static Palette> {
        match self.look {
            Look::RacingGreen => Some(&GREEN),
            Look::Paper => Some(&PAPER),
            Look::Terminal => None,
        }
    }

    fn color(&self, hex: u32) -> Color {
        let [_, r, g, b] = hex.to_be_bytes();
        match self.depth {
            Depth::True => Color::Rgb(r, g, b),
            _ => Color::Indexed(nearest_256(r, g, b)),
        }
    }

    pub fn pen(&self, pen: impl Into<Pen>) -> Style {
        let pen = pen.into();
        let style = match (self.palette(), self.mono()) {
            (Some(p), _) => Style::new().fg(self.color(p.tone(pen.tone))),
            (None, true) => match pen.tone {
                Tone::Ink | Tone::Mint => Style::new(),
                Tone::Mute => Style::new().add_modifier(Modifier::DIM),
                Tone::Flag | Tone::Red => Style::new().add_modifier(Modifier::BOLD),
                Tone::Sky => Style::new().add_modifier(Modifier::UNDERLINED),
            },
            (None, false) => match pen.tone {
                Tone::Ink => Style::new(),
                Tone::Mute => Style::new().fg(Color::DarkGray),
                Tone::Flag => Style::new().fg(Color::Yellow),
                Tone::Red => Style::new().fg(Color::LightRed),
                Tone::Sky => Style::new().fg(Color::Cyan),
                Tone::Mint => Style::new().fg(Color::Green),
            },
        };
        if pen.bold {
            style.add_modifier(Modifier::BOLD)
        } else {
            style
        }
    }

    pub fn block(&self, tone: Tone) -> Style {
        match (self.palette(), tone) {
            (Some(p), Tone::Flag) => Style::new().fg(self.color(p.flag_block)),
            _ => self.pen(tone),
        }
    }

    pub fn soft_block(&self, tone: Tone) -> f32 {
        match (self.palette(), tone) {
            (Some(p), Tone::Flag) => p.flag_soft,
            _ => 0.7,
        }
    }

    pub fn tint(&self, tone: Tone) -> Option<Color> {
        const STRENGTH: u32 = 24;
        let p = self.palette()?;
        let (over, under) = (p.tone(tone).to_be_bytes(), p.card.to_be_bytes());
        let mixed = std::array::from_fn(|i| {
            let sum = u32::from(over[i]) * STRENGTH + u32::from(under[i]) * (100 - STRENGTH);
            (sum / 100) as u8
        });
        Some(self.color(u32::from_be_bytes(mixed)))
    }

    pub fn fill(&self, fill: Fill) -> Style {
        let bold = Modifier::BOLD;
        let Some(p) = self.palette() else {
            let reversed = Style::new().add_modifier(Modifier::REVERSED);
            return match (fill, self.mono()) {
                (Fill::Page | Fill::Card, _) => Style::new().fg(Color::Reset).bg(Color::Reset),
                (Fill::Track, false) => Style::new().fg(Color::DarkGray),
                (Fill::Track, true) => Style::new(),
                (Fill::Raised, _) => reversed,
                (Fill::Hover, _) => reversed.add_modifier(bold),
                (Fill::Flag | Fill::Danger, true) => reversed.add_modifier(bold),
                (Fill::Flag, false) => Style::new().fg(Color::Black).bg(Color::Yellow),
                (Fill::Danger, false) => Style::new().fg(Color::Black).bg(Color::LightRed),
            };
        };
        let on = |bg: u32, fg: u32| Style::new().bg(self.color(bg)).fg(self.color(fg));
        match fill {
            Fill::Page => on(p.bg, p.ink),
            Fill::Card => on(p.card, p.ink),
            Fill::Raised => on(p.raised, p.ink),
            Fill::Hover => on(p.hover, p.ink),
            Fill::Flag => on(p.flag, p.on_flag).add_modifier(bold),
            Fill::Danger => on(p.red, p.on_red).add_modifier(bold),
            Fill::Track => on(p.track, p.mute),
        }
    }

    pub fn line(&self) -> Style {
        match self.palette() {
            Some(p) => Style::new().fg(self.color(p.line)),
            None => self.pen(Tone::Mute),
        }
    }

    pub fn flag_edge(&self) -> Style {
        match self.palette() {
            Some(p) => Style::new().fg(self.color(p.flag)),
            None => self.pen(Tone::Flag.bold()),
        }
    }

    pub fn alarm_edge(&self) -> Style {
        match self.palette() {
            Some(p) => Style::new().fg(self.color(p.red)),
            None => self.pen(Tone::Red.bold()),
        }
    }

    pub fn dimmed(&self) -> Style {
        match self.palette() {
            Some(p) => Style::new().fg(self.color(p.line)).bg(self.color(p.bg)),
            None => self.pen(Tone::Mute),
        }
    }
}

fn nearest_256(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |v: u8| {
        (0..6u8)
            .min_by_key(|i| v.abs_diff(STEPS[usize::from(*i)]))
            .unwrap_or(0)
    };
    let (ri, gi, bi) = (step(r), step(g), step(b));
    let cube = [ri, gi, bi].map(|i| STEPS[usize::from(i)]);
    let grey_index = ((u16::from(r) + u16::from(g) + u16::from(b)) / 3).saturating_sub(8) / 10;
    let grey_index = grey_index.min(23) as u8;
    let grey = 8 + 10 * grey_index;
    let distance = |c: [u8; 3]| {
        [r, g, b]
            .iter()
            .zip(c)
            .map(|(a, b)| u32::from(a.abs_diff(b)).pow(2))
            .sum::<u32>()
    };
    if distance([grey; 3]) < distance(cube) {
        232 + grey_index
    } else {
        16 + 36 * ri + 6 * gi + bi
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::ui::testing::contrast;

    fn depth(vars: &[(&str, &str)]) -> Depth {
        Depth::detect(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_string())
        })
    }

    #[test]
    fn depth_follows_the_environment_and_no_color_wins() {
        assert_eq!(depth(&[("COLORTERM", "truecolor")]), Depth::True);
        assert_eq!(depth(&[("TERM", "xterm-256color")]), Depth::Indexed);
        assert_eq!(depth(&[("TERM", "vt100")]), Depth::Basic);
        let no_color = [("NO_COLOR", "1"), ("COLORTERM", "truecolor")];
        assert_eq!(depth(&no_color), Depth::Mono);
        assert_eq!(depth(&[("NO_COLOR", ""), ("TERM", "linux")]), Depth::Basic);
    }

    #[test]
    fn a_palette_needs_256_colours_or_the_terminal_look_is_used() {
        assert_eq!(Theme::new(Look::Paper, Depth::Basic).look, Look::Terminal);
        assert_eq!(Theme::new(Look::Paper, Depth::Indexed).look, Look::Paper);
        assert!(Theme::new(Look::RacingGreen, Depth::Mono).outlined());
    }

    #[test]
    fn all_text_reaches_the_wcag_contrast_minimum() {
        use Tone::{Flag, Ink, Mint, Mute, Red, Sky};
        let mut faint = Vec::new();
        for look in [Look::RacingGreen, Look::Paper] {
            for depth in [Depth::True, Depth::Indexed] {
                let theme = Theme::new(look, depth);
                let mut check = |what: String, text, under| {
                    let contrast = contrast(text, under);
                    if contrast < 4.5 {
                        faint.push(format!("{look:?} {depth:?} {what} {contrast:.2}"));
                    }
                };
                for fill in [Fill::Page, Fill::Card, Fill::Raised, Fill::Hover] {
                    for tone in [Ink, Mute, Flag, Red, Sky, Mint] {
                        let (text, under) =
                            (theme.pen(tone).fg.unwrap(), theme.fill(fill).bg.unwrap());
                        check(format!("{tone:?} on {fill:?}"), text, under);
                    }
                }
                for fill in [Fill::Flag, Fill::Danger, Fill::Track] {
                    let style = theme.fill(fill);
                    check(
                        format!("text on {fill:?}"),
                        style.fg.unwrap(),
                        style.bg.unwrap(),
                    );
                }
            }
        }
        assert!(faint.is_empty(), "below 4.5 to 1: {faint:#?}");
    }

    #[test]
    fn large_blocks_stand_out_from_the_card() {
        for look in [Look::RacingGreen, Look::Paper] {
            for depth in [Depth::True, Depth::Indexed] {
                let theme = Theme::new(look, depth);
                let card = theme.fill(Fill::Card).bg.unwrap();
                for tone in [Tone::Flag, Tone::Red, Tone::Mint] {
                    let contrast = contrast(theme.block(tone).fg.unwrap(), card);
                    assert!(contrast >= 3.0, "{look:?} {depth:?} {tone:?} {contrast:.2}");
                }
            }
        }
        let paper = Theme::new(Look::Paper, Depth::True);
        assert_ne!(paper.block(Tone::Flag), paper.pen(Tone::Flag));
    }

    #[test]
    fn no_color_uses_no_colour_at_all() {
        let mono = Theme::new(Look::RacingGreen, Depth::Mono);
        for tone in [
            Tone::Ink,
            Tone::Mute,
            Tone::Flag,
            Tone::Red,
            Tone::Sky,
            Tone::Mint,
        ] {
            assert_eq!(mono.pen(tone).fg, None);
        }
        for fill in [
            Fill::Raised,
            Fill::Hover,
            Fill::Flag,
            Fill::Danger,
            Fill::Track,
        ] {
            let style = mono.fill(fill);
            assert_eq!((style.fg, style.bg), (None, None), "{fill:?}");
        }
        assert!(
            mono.fill(Fill::Flag)
                .add_modifier
                .contains(Modifier::REVERSED)
        );
    }
}
