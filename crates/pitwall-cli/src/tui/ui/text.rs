use std::borrow::Cow;

use ratatui::text::Line;

pub fn width(text: &str) -> u16 {
    u16::try_from(Line::raw(text).width()).unwrap_or(u16::MAX)
}

fn hidden(c: char) -> bool {
    let reorders = matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    c.is_control() || reorders
}

pub fn clean(text: &str) -> Cow<'_, str> {
    if text.chars().any(hidden) {
        Cow::Owned(text.chars().filter(|c| !hidden(*c)).collect())
    } else {
        Cow::Borrowed(text)
    }
}

pub fn fit(text: &str, max: u16) -> Cow<'_, str> {
    let text = clean(text);
    if width(&text) <= max {
        return text;
    }
    let mut kept = String::new();
    for c in text.chars() {
        kept.push(c);
        if width(&kept) >= max {
            kept.pop();
            break;
        }
    }
    if max > 0 {
        kept.push('…');
    }
    Cow::Owned(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_is_kept_and_long_text_ends_in_an_ellipsis() {
        assert_eq!(fit("storefront", 10), "storefront");
        assert_eq!(fit("storefront", 6), "store…");
        assert_eq!(fit("storefront", 1), "…");
        assert_eq!(fit("storefront", 0), "");
        assert_eq!(fit("日本語の名前", 7), "日本語…", "two cells each");
        assert_eq!(fit("日本語の名前", 6), "日本…");
    }

    #[test]
    fn control_characters_and_marks_that_reorder_a_line_never_reach_the_screen() {
        assert_eq!(clean("a\x1b[31mb\tc\n"), "a[31mbc");
        assert_eq!(fit("na\x07me", 10), "name");
        assert_eq!(clean("safe\u{202e}exe.txt\u{2066}"), "safeexe.txt");
    }
}
