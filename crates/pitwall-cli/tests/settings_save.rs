use std::fs;
use std::time::{Duration, Instant};

use clap::Parser;
use pitwall_cli::config::{Change, ConfigArgs, Setting, ThemeChoice, load, save};

#[test]
fn a_missing_file_and_folder_are_created() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pitwall").join("config.toml");
    let config = save(&path, Change::Theme(ThemeChoice::Paper)).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "theme = \"paper\"\n");
    assert_eq!(config.theme, ThemeChoice::Paper);
    assert_eq!(config.path.as_deref(), Some(path.as_path()));
}

#[test]
fn every_save_lands_on_top_of_the_ones_before() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    fs::write(&path, "# mine\nfuture = 1\n").unwrap();
    save(&path, Change::Mouse(false)).unwrap();
    save(&path, Change::LiveChecks(false)).unwrap();
    let config = save(&path, Change::IdleExit(Duration::from_secs(600))).unwrap();
    assert!(!config.mouse && !config.daemon.live_checks);
    assert_eq!(config.daemon.idle_exit, Duration::from_secs(600));
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("# mine\nfuture = 1\n"), "{text}");
    assert_eq!(
        fs::read_dir(dir.path()).unwrap().count(),
        1,
        "temp file left"
    );
}

#[test]
fn a_file_that_does_not_parse_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    for broken in ["theme = \n", "interval = 'soon'\n"] {
        fs::write(&path, broken).unwrap();
        let err = save(&path, Change::Mouse(true)).err().unwrap().to_string();
        assert!(
            err.contains("config.toml") && err.starts_with("Not saved: "),
            "{err}"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    }
}

#[test]
fn a_value_the_reader_would_refuse_is_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let err = save(&path, Change::Interval(Duration::ZERO)).err().unwrap();
    assert!(err.to_string().contains("interval"), "{err}");
    assert!(!path.exists());
}

#[test]
fn saves_that_arrive_together_all_land() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    for _ in 0..20 {
        fs::write(&path, "").unwrap();
        std::thread::scope(|scope| {
            for change in [Change::Mouse(false), Change::FullCmd(true)] {
                let path = &path;
                scope.spawn(move || save(path, change).map(drop).unwrap());
            }
        });
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("mouse") && text.contains("full_cmd"),
            "{text}"
        );
    }
}

#[derive(clap::Parser)]
struct Cli {
    #[command(flatten)]
    config: ConfigArgs,
}

#[test]
fn the_command_line_still_wins_after_a_change_from_inside_pitwall() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let cli = Cli::parse_from([
        "pitwall",
        "--config",
        path.to_str().unwrap(),
        "--theme",
        "terminal",
    ]);
    fs::write(&path, "").unwrap();
    let config = load(&cli.config).unwrap();

    let next = config.change(Change::Theme(ThemeChoice::Paper)).unwrap();
    let next = next.change(Change::Mouse(false)).unwrap();

    assert_eq!(next.theme, ThemeChoice::Terminal);
    assert!(next.overridden(Setting::Theme) && !next.mouse);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("theme = \"paper\""), "{text}");
}

#[test]
fn a_folder_that_stays_locked_ends_the_save_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let held = fs::File::open(dir.path()).unwrap();
    held.lock().unwrap();
    let asked = Instant::now();
    let err = save(&path, Change::Mouse(false)).err().unwrap().to_string();
    assert!(asked.elapsed() < Duration::from_secs(10));
    assert!(
        err.contains("another program") && !err.contains("os error"),
        "{err}"
    );
    assert!(!path.exists());
    drop(held);
    save(&path, Change::Mouse(false)).unwrap();
}
