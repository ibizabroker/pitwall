use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

use super::encode::Format;
use super::raster::Rgb;
use crate::config::GraphicsChoice;
use rustix::event::{PollFd, PollFlags, Timespec, poll};

const QUESTIONS: &str = concat!(
    "\x1b[>q",
    "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\",
    "\x1b_Gi=32,s=1,v=1,a=q,t=d,f=100;",
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAMAAAAoyzS7AAAAA1BMVEUAAACnej3aAAAAAXRSTlMAQObYZgAAAApJREFUeJxjYAAAAAIAAUivpHEAAAAASUVORK5CYII=",
    "\x1b\\",
    "\x1b[16t\x1b[14t\x1b[18t",
    "\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[c",
);

const TERMINAL_REPLY_WAIT: Duration = Duration::from_secs(1);

fn may_ask(choice: GraphicsChoice, var: impl Fn(&str) -> Option<String>) -> bool {
    let set = |name| var(name).is_some_and(|value| !value.is_empty());
    let term = var("TERM").unwrap_or_default();
    let muxed = set("TMUX") || set("STY") || set("ZELLIJ");
    let muxed = muxed || term.starts_with("tmux") || term.starts_with("screen");
    match choice {
        GraphicsChoice::Off => false,
        GraphicsChoice::Auto => !muxed && !set("NO_COLOR") && term != "dumb",
        GraphicsChoice::On => !set("NO_COLOR"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Terminal {
    pub cell: (u16, u16),
    pub format: Format,
    pub habits: Habits,
    pub own: OwnColors,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnColors {
    pub text: Rgb,
    pub page: Rgb,
}

pub const UNTOLD: OwnColors = OwnColors {
    text: Rgb(216, 216, 216),
    page: Rgb(0, 0, 0),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Habits {
    pub under_text: bool,
    pub survives_text: bool,
}

const UNKNOWN_TERMINAL: Habits = Habits {
    under_text: false,
    survives_text: false,
};
const FULL: Habits = Habits {
    under_text: true,
    survives_text: true,
};

const KNOWN: [(&str, Habits); 6] = [
    ("rex", FULL),
    ("ghostty", FULL),
    ("kitty", FULL),
    ("iterm2", FULL),
    (
        "wezterm",
        Habits {
            under_text: true,
            survives_text: false,
        },
    ),
    (
        "konsole",
        Habits {
            under_text: false,
            survives_text: true,
        },
    ),
];

impl Habits {
    fn of(name: &str) -> Habits {
        let name = name.to_ascii_lowercase();
        let known = KNOWN.iter().find(|(start, _)| name.starts_with(start));
        known.map_or(UNKNOWN_TERMINAL, |(_, habits)| *habits)
    }
}

pub fn ask(choice: GraphicsChoice) -> Option<Terminal> {
    let var = |name: &str| std::env::var(name).ok();
    if !may_ask(choice, var) || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return None;
    }
    let mut out = io::stdout().lock();
    out.write_all(QUESTIONS.as_bytes())
        .and_then(|()| out.flush())
        .ok()?;
    let reply = read_reply(TERMINAL_REPLY_WAIT);
    let size = crossterm::terminal::window_size().ok();
    let measured = size.and_then(|s| cell_of((s.width, s.height), (s.columns, s.rows)));
    understand(&reply, measured, choice)
}

fn read_reply(patience: Duration) -> Vec<u8> {
    let stdin = rustix::stdio::stdin();
    let deadline = Instant::now() + patience;
    let mut reply = Vec::new();
    let mut byte = [0];
    while !is_complete(&reply) {
        let left = deadline.saturating_duration_since(Instant::now());
        let wait = Timespec {
            tv_sec: left.as_secs().cast_signed(),
            tv_nsec: left.subsec_nanos().into(),
        };
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        match poll(&mut fds, Some(&wait)) {
            Err(rustix::io::Errno::INTR) if !left.is_zero() => continue,
            Ok(1..) => {}
            _ => break,
        }
        match rustix::io::read(stdin, &mut byte) {
            Ok(1) => reply.push(byte[0]),
            _ => break,
        }
    }
    reply
}

fn is_complete(reply: &[u8]) -> bool {
    reply.ends_with(b"c") && sequences(reply).any(|s| s.starts_with("[?") && s.ends_with('c'))
}

fn sequences(reply: &[u8]) -> impl Iterator<Item = &str> {
    reply
        .split(|b| *b == 0x1b)
        .skip(1)
        .filter_map(|part| str::from_utf8(part).ok())
}

fn understand(
    reply: &[u8],
    measured: Option<(u16, u16)>,
    choice: GraphicsChoice,
) -> Option<Terminal> {
    let takes = |image: &str| {
        let mut answers = sequences(reply).filter_map(|s| s.strip_prefix(image));
        answers.any(|rest| rest.ends_with(";OK"))
    };
    if !takes("_Gi=31") && choice != GraphicsChoice::On {
        return None;
    }
    let name = sequences(reply)
        .find_map(|s| s.strip_prefix("P>|"))
        .unwrap_or_default();
    let size = |kind: &str| {
        sequences(reply).find_map(|s| {
            let (height, width) = s.strip_prefix(kind)?.strip_suffix('t')?.split_once(';')?;
            Some((width.parse::<u16>().ok()?, height.parse::<u16>().ok()?))
        })
    };
    let reported = size("[6;").filter(|(w, h)| *w > 0 && *h > 0);
    let divided = || cell_of(size("[4;")?, size("[8;")?);
    let cell = measured.or(reported).or_else(divided)?;
    let format = if takes("_Gi=32") {
        Format::Png
    } else {
        Format::Pixels
    };
    Some(Terminal {
        cell,
        format,
        habits: Habits::of(name),
        own: own_colors(reply).unwrap_or(UNTOLD),
    })
}

fn own_colors(reply: &[u8]) -> Option<OwnColors> {
    let color = |kind: &str| sequences(reply).find_map(|s| color_of(s.strip_prefix(kind)?));
    Some(OwnColors {
        text: color("]10;")?,
        page: color("]11;")?,
    })
}

fn color_of(told: &str) -> Option<Rgb> {
    let told = told.trim_end_matches('\x07');
    let parts = told
        .strip_prefix("rgb:")
        .or_else(|| told.strip_prefix("rgba:"))?;
    let mut levels = parts.split('/').map(|digits| {
        let most = match digits.len() {
            1..=4 => (1u32 << (4 * digits.len())) - 1,
            _ => return None,
        };
        let level = u32::from_str_radix(digits, 16).ok()?;
        u8::try_from(level * 255 / most).ok()
    });
    let mut level = || levels.next().flatten();
    Some(Rgb(level()?, level()?, level()?))
}

pub fn cell_of(pixels: (u16, u16), cells: (u16, u16)) -> Option<(u16, u16)> {
    let (width, height) = (
        pixels.0.checked_div(cells.0)?,
        pixels.1.checked_div(cells.1)?,
    );
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REX: &[u8] = b"\x1bP>|rex 1.0.2\x1b\\\x1b_Gi=31;OK\x1b\\\x1b_Gi=32;OK\x1b\\\x1b[6;28;14t\x1b[4;2016;2912t\x1b[8;72;208t\x1b]10;rgb:1717/2424/1e1e\x1b\\\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b[?62;22c";

    fn allowed(choice: GraphicsChoice, vars: &[(&str, &str)]) -> bool {
        may_ask(choice, |name| {
            let found = vars.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| (*value).to_owned())
        })
    }

    #[test]
    fn a_terminal_that_shows_images_is_recognised() {
        let terminal = understand(REX, None, GraphicsChoice::Auto).unwrap();
        assert_eq!(
            terminal,
            Terminal {
                cell: (14, 28),
                format: Format::Png,
                habits: FULL,
                own: OwnColors {
                    text: Rgb(0x17, 0x24, 0x1e),
                    page: Rgb(255, 255, 255),
                },
            }
        );
        let measured = understand(REX, Some((18, 36)), GraphicsChoice::Auto).unwrap();
        assert_eq!(measured.cell, (18, 36));
    }

    #[test]
    fn a_cell_is_worked_out_when_the_terminal_does_not_report_it() {
        let reply = b"\x1b_Gi=31;OK\x1b\\\x1b[4;480;800t\x1b[8;24;80t\x1b[?62c";
        let terminal = understand(reply, None, GraphicsChoice::Auto).unwrap();
        assert_eq!(
            terminal,
            Terminal {
                cell: (10, 20),
                format: Format::Pixels,
                habits: UNKNOWN_TERMINAL,
                own: UNTOLD,
            }
        );
        let unknown = b"\x1b_Gi=31;OK\x1b\\\x1b[?62c";
        assert_eq!(understand(unknown, None, GraphicsChoice::Auto), None);
    }

    #[test]
    fn other_answers_mean_plain_cells() {
        for reply in [
            &b""[..],
            b"\x1b[?62;22c",
            b"\x1b_Gi=31;ENOTSUPPORTED:\x1b\\\x1b[?62c",
            b"_Gi=31;OK",
            b"\x1b[6;28;14t\x1b[?62c",
        ] {
            assert_eq!(understand(reply, Some((9, 20)), GraphicsChoice::Auto), None);
        }
        assert!(understand(b"\x1b[?62c", Some((9, 20)), GraphicsChoice::On).is_some());
    }

    #[test]
    fn the_terminals_own_colours_are_read_in_every_form_or_not_at_all() {
        let own = |reply: &str| own_colors(reply.as_bytes());
        let expected = Some(OwnColors {
            text: Rgb(255, 0, 136),
            page: Rgb(18, 52, 86),
        });
        for reply in [
            "\x1b]10;rgb:ffff/0000/8888\x1b\\\x1b]11;rgb:1212/3434/5656\x1b\\\x1b[?62c",
            "\x1b]10;rgb:ff/00/88\x07\x1b]11;rgba:12/34/56/cc\x07\x1b[?62c",
            "\x1b]11;rgb:12/34/56\x07\x1b]10;rgb:f/0/8\x07\x1b[?62c",
        ] {
            assert_eq!(own(reply), expected, "{reply:?}");
            assert!(is_complete(reply.as_bytes()));
        }
        for reply in [
            "\x1b[?62c",
            "\x1b]11;rgb:12/34/56\x07\x1b[?62c",
            "\x1b]10;?\x07\x1b]11;?\x07",
            "\x1b]10;rgb:ff/00\x07\x1b]11;rgb:12/34/56\x07",
            "\x1b]10;rgb:ff/00/fffff\x07\x1b]11;rgb:12/+/x\x07",
        ] {
            assert_eq!(own(reply), None, "{reply:?}");
        }
    }

    #[test]
    fn reading_stops_at_the_device_attributes() {
        assert!(is_complete(REX));
        assert!((0..REX.len()).all(|end| !is_complete(&REX[..end])));
        assert!(!is_complete(b"c"));
    }

    #[test]
    fn the_environment_and_the_user_can_turn_images_off() {
        use GraphicsChoice::{Auto, Off, On};
        assert!(allowed(
            Auto,
            &[("TERM", "xterm-256color"), ("NO_COLOR", "")]
        ));
        for (name, value) in [
            ("TMUX", "/tmp/tmux-501/default,1,0"),
            ("TERM", "tmux-256color"),
            ("TERM", "screen"),
            ("STY", "1.pts"),
            ("ZELLIJ", "0"),
            ("NO_COLOR", "1"),
        ] {
            assert!(!allowed(Auto, &[(name, value)]), "{name}={value}");
        }
        assert!(!allowed(Off, &[]));
        assert!(allowed(On, &[("TMUX", "x")]));
        assert!(!allowed(On, &[("NO_COLOR", "1")]));
    }
}
