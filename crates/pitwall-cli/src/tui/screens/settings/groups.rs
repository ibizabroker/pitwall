use std::time::Duration;

use pitwall_core::snapshot::{Os, Threshold};

use super::Msg;
use super::choice::{Choice, Group, HELD, HELD_ONCE, pick};
use crate::config::{Change, Config, GraphicsChoice, Setting};
use crate::tui::actions::Action;
use crate::tui::screens::World;

pub fn title(setting: Setting) -> &'static str {
    match setting {
        Setting::Theme => "Look",
        Setting::Graphics => "Draw cards and charts as images",
        Setting::Thresholds => "Warn me when a limit passes",
        Setting::Interval => "How often to refresh",
        Setting::IdleExit => "Stay ready after I close pitwall",
        Setting::LiveChecks => "Ask each agent for fresh limits",
        Setting::ShowAccountEmail => "Account emails in exported data",
        Setting::FullCmd => "Show full commands",
        Setting::Mouse => "Use the mouse",
    }
}

pub fn alerts(config: &Config) -> Group {
    let now = &config.daemon.saved.settings.thresholds;
    let choices = Threshold::ALL.into_iter().filter_map(|level| {
        let percent = level.percent()?.get();
        Some(Choice {
            label: format!("{percent:.0}%"),
            on: now.contains(&level),
            busy: false,
            action: Action::Settings(Msg::Alert(level)),
        })
    });
    Group {
        title: title(Setting::Thresholds),
        says: match now.is_empty() {
            true => "Nothing is ticked, so pitwall marks no limit.",
            false => "Marks the limit and adds it to Activity at each level you pick.",
        }
        .into(),
        held: config.overridden(Setting::Thresholds).then_some(HELD_ONCE),
        choices: choices.collect(),
        inline: false,
    }
}

fn times(now: Duration, usual: &[(&str, u64)], change: fn(Duration) -> Change) -> Vec<Choice> {
    let mut all: Vec<(Duration, String)> = usual
        .iter()
        .map(|(label, ms)| (Duration::from_millis(*ms), (*label).to_string()))
        .collect();
    if all.iter().all(|(time, _)| *time != now) {
        all.push((now, spoken(now)));
        all.sort();
    }
    all.into_iter()
        .map(|(time, label)| Choice {
            label,
            on: time == now,
            busy: false,
            action: Action::Save(change(time)),
        })
        .collect()
}

fn spoken(time: Duration) -> String {
    let ms = time.as_millis();
    let (n, unit) = match ms {
        ms if ms >= 3_600_000 && ms.is_multiple_of(3_600_000) => (ms / 3_600_000, "hour"),
        ms if ms >= 60_000 && ms.is_multiple_of(60_000) => (ms / 60_000, "minute"),
        ms if ms >= 1000 && ms.is_multiple_of(1000) => (ms / 1000, "second"),
        _ => (0, ""),
    };
    if n == 0 || !time.subsec_nanos().is_multiple_of(1_000_000) {
        format!("{} seconds", time.as_secs_f64())
    } else if n == 1 {
        format!("1 {unit}")
    } else {
        format!("{n} {unit}s")
    }
}

pub fn refresh(config: &Config) -> Group {
    let usual = [
        ("½ second", 500),
        ("1 second", 1000),
        ("2 seconds", 2000),
        ("5 seconds", 5000),
    ];
    Group {
        title: title(Setting::Interval),
        says: "Slower uses less battery.".into(),
        held: config.overridden(Setting::Interval).then_some(HELD_ONCE),
        choices: times(
            config.daemon.saved.settings.interval,
            &usual,
            Change::Interval,
        ),
        inline: false,
    }
}

pub fn stay(config: &Config) -> Group {
    let usual = [
        ("2 minutes", 120_000),
        ("10 minutes", 600_000),
        ("1 hour", 3_600_000),
    ];
    Group {
        title: title(Setting::IdleExit),
        says: "Opens faster next time. Then it switches itself off.".into(),
        held: config.overridden(Setting::IdleExit).then_some(HELD_ONCE),
        choices: times(
            config.daemon.saved.settings.idle_exit,
            &usual,
            Change::IdleExit,
        ),
        inline: false,
    }
}

fn switch(now: bool, change: fn(bool) -> Change) -> Vec<Choice> {
    [("On", true), ("Off", false)]
        .map(|(label, on)| pick(label, on == now, change(on)))
        .into()
}

pub fn live_checks(world: &World) -> Group {
    let place = world.place();
    Group {
        title: title(Setting::LiveChecks),
        says: format!(
            "Runs the Claude Code and Codex commands for you. \
             Off shows the last numbers they saved on {place}."
        ),
        held: world
            .config
            .overridden(Setting::LiveChecks)
            .then_some(HELD_ONCE),
        choices: switch(
            world.config.daemon.saved.settings.live_checks,
            Change::LiveChecks,
        ),
        inline: true,
    }
}

pub fn emails(config: &Config) -> Group {
    Group {
        title: title(Setting::ShowAccountEmail),
        says: "The addresses you signed in with. This starts off.".into(),
        held: config.overridden(Setting::ShowAccountEmail).then_some(HELD),
        choices: switch(config.view.show_account_email, Change::ShowAccountEmail),
        inline: true,
    }
}

pub fn commands(config: &Config) -> Group {
    Group {
        title: title(Setting::FullCmd),
        says: "In a program's details and in exported data. They can contain passwords, so \
               this starts off."
            .into(),
        held: config.overridden(Setting::FullCmd).then_some(HELD),
        choices: switch(config.view.full_cmd, Change::FullCmd),
        inline: true,
    }
}

pub fn mouse(world: &World) -> Group {
    let config = world.config;
    let held = config.overridden(Setting::Mouse);
    let says = if held && !config.mouse {
        "Your mouse now belongs to the terminal."
    } else if config.mouse && world.snapshot.host.os != Os::Macos {
        "To select text, hold Shift while you drag."
    } else if config.mouse {
        "To select text, hold Shift while you drag. Some terminals use Option instead."
    } else {
        "Your mouse now belongs to the terminal. To turn it on again, reach On with the \
         arrow keys and press Enter."
    };
    Group {
        title: title(Setting::Mouse),
        says: says.into(),
        held: held.then_some(HELD),
        choices: switch(config.mouse, Change::Mouse),
        inline: true,
    }
}

pub fn images(config: &Config) -> Vec<Choice> {
    let choices = [
        ("Automatic", GraphicsChoice::Auto),
        ("On", GraphicsChoice::On),
        ("Off", GraphicsChoice::Off),
    ];
    choices
        .map(|(label, when)| pick(label, when == config.graphics, Change::Graphics(when)))
        .into()
}
