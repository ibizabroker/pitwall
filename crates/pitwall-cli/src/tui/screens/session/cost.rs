use std::sync::LazyLock;

use pitwall_core::prices::{Prices, Prompt};
use pitwall_core::snapshot::{CostBasis, Harness, Session, TokenTotals};
use pitwall_core::units::Usd;
use ratatui::layout::Rect;

use crate::tui::screens::words;
use crate::tui::ui::{Surface, Tone, Ui, layout};

static PRICES: LazyLock<Prices> = LazyLock::new(Prices::bundled);

struct Part {
    name: String,
    tokens: u64,
    cost: Option<Usd>,
}

fn parts(session: &Session) -> Vec<Part> {
    let Some(transcript) = &session.transcript else {
        return Vec::new();
    };
    let TokenTotals {
        input,
        output,
        cache_read,
        cache_write,
        cache_write_1h,
    } = transcript.tokens;
    let none = TokenTotals::default;
    let mut parts = [
        (
            format!("Written by {}", words::agent_name(session.harness)),
            output,
            TokenTotals { output, ..none() },
        ),
        (
            "Read the first time".into(),
            input,
            TokenTotals { input, ..none() },
        ),
        (
            "Read again, cheaper".into(),
            cache_read,
            TokenTotals {
                cache_read,
                ..none()
            },
        ),
        (
            "Stored to read again".into(),
            cache_write,
            TokenTotals {
                cache_write,
                cache_write_1h,
                ..none()
            },
        ),
    ]
    .map(|(name, tokens, alone)| Part {
        name,
        tokens,
        cost: transcript
            .model
            .as_deref()
            .and_then(|model| PRICES.cost(model, Prompt::Short, &alone)),
    })
    .into_iter()
    .collect::<Vec<_>>();
    let sum: Option<u64> = parts.iter().map(|part| Some(part.cost?.0)).sum();
    let listed = transcript
        .cost
        .as_ref()
        .filter(|cost| cost.basis == CostBasis::PriceTable);
    let rounding = 4;
    if !listed
        .zip(sum)
        .is_some_and(|(cost, sum)| cost.usd.0.abs_diff(sum) <= rounding)
    {
        parts.iter_mut().for_each(|part| part.cost = None);
    }
    parts.retain(|part| part.tokens > 0);
    parts.sort_by_key(|part| std::cmp::Reverse(part.tokens));
    parts
}

fn count(tokens: u64, short: bool) -> String {
    match tokens {
        9_950_000.. if short => return format!("{:.0}M", tokens as f64 / 1e6),
        999_500.. if short => return format!("{:.1}M", tokens as f64 / 1e6),
        1_000.. if short => return format!("{:.0}K", tokens as f64 / 1e3),
        _ => {}
    }
    let digits = tokens.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

const NAME: u16 = 20;
const COST: u16 = 8;

fn figure(session: &Session) -> String {
    let cost = session.transcript.as_ref().and_then(|t| t.cost.as_ref());
    match cost {
        Some(cost) if cost.basis == CostBasis::Reported => words::dollars(cost.usd),
        Some(cost) if cost.usd > Usd(0) || !session.reading_transcript => {
            let whole = session.transcript.as_ref();
            let unpriced = whole.is_some_and(|t| !t.unpriced.is_empty());
            let partly = session.reading_transcript || unpriced;
            let says = if partly { "At least" } else { "Estimate" };
            format!("{says} {}", words::dollars(cost.usd))
        }
        _ if session.reading_transcript => "Still adding up".into(),
        _ => "Not known".into(),
    }
}

fn source(session: &Session) -> String {
    let agent = words::agent_name(session.harness);
    let Some(transcript) = &session.transcript else {
        return format!("pitwall can't see how much {agent} has used here.");
    };
    if session.reading_transcript {
        return "pitwall is still reading what this session used.".into();
    }
    if let Some(missing) = words::no_price(session) {
        return match transcript.cost {
            Some(_) => format!("{missing}, so it cost more than this. The rest is at list prices."),
            None => format!("{missing}."),
        };
    }
    match (&transcript.cost, &transcript.model) {
        (Some(cost), _) if cost.basis == CostBasis::Reported => {
            format!("This figure comes from {agent}.")
        }
        (Some(cost), _) if cost.basis == CostBasis::ReportedThenPriced => {
            "Claude Code's own total, and what the conversation file shows since it was saved. \
             On a plan, you don't pay this."
                .into()
        }
        (Some(_), _) if session.harness == Harness::ClaudeCode => {
            "Counted from the conversation file. Claude Code's own total can be higher. \
             On a plan, you don't pay this."
                .into()
        }
        (Some(_), _) => "Worked out from list prices. On a plan, you don't pay this.".into(),
        (None, Some(_)) => "pitwall can't tell what it cost.".into(),
        (None, None) => format!("pitwall can't tell which model {agent} used."),
    }
}

fn split_rows(session: &Session) -> u16 {
    match u16::try_from(parts(session).len()).unwrap_or(0) {
        0 => 0,
        rows => rows + 1,
    }
}

pub fn height(session: &Session, width: u16) -> u16 {
    let says = words::rows(&source(session), width.saturating_sub(4)).max(2);
    match split_rows(session) {
        0 => 4 + says,
        rows => 4 + rows + 1 + says,
    }
}

pub fn draw(ui: &mut Ui, area: Rect, session: &Session) {
    let inner = ui.card(area, Surface::Card);
    let head = layout::row(inner, 0);
    let used = ui.text(head, "Cost so far", Tone::Ink.bold());
    let rest = layout::left(head, used + 1).1;
    ui.right(rest, &figure(session), Tone::Ink.bold());
    let mut body = layout::top(inner, 2).1;
    let parts = parts(session);
    if !parts.is_empty() {
        let fits = body.width >= NAME + 5 + COST;
        let priced = fits && parts.iter().any(|part| part.cost.is_some());
        let split = |row: Rect| {
            let (row, cost) = layout::right(row, if priced { COST } else { 0 });
            let (name, tokens) = layout::left(row, NAME);
            (name, tokens, cost)
        };
        let row = layout::row(body, 0);
        ui.text(row, "Tokens, roughly words", Tone::Mute);
        if priced {
            ui.right(split(row).2, "Cost", Tone::Mute);
        }
        for (part, i) in parts.iter().zip(1..) {
            let (name, tokens, cost) = split(layout::row(body, i));
            ui.text(name, &part.name, Tone::Ink);
            ui.right(tokens, &count(part.tokens, tokens.width < 11), Tone::Mute);
            if let Some(usd) = part.cost.filter(|_| priced) {
                ui.right(cost, &words::dollars(usd), Tone::Ink);
            }
        }
        body = layout::top(body, split_rows(session) + 1).1;
    }
    if body.height >= 2 {
        ui.paragraph(body, &source(session), Tone::Mute);
    }
}
