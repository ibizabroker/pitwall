pub mod actions;
pub mod cost;
pub mod display;
pub mod errands;
pub mod graphics;
pub mod history;
pub mod link;
pub mod pace;
pub mod saving;
pub mod screens;
pub mod shell;
pub mod stopping;
pub mod ui;

use std::io::{self, Stdout, Write};
use std::sync::mpsc::{self, Receiver, RecvError, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::cursor::Show;
use crossterm::event::{
    DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture, Event,
};
use crossterm::execute;
use crossterm::terminal::{
    BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate, EnterAlternateScreen,
    enable_raw_mode,
};
use pitwall_core::Snapshot;
use pitwall_core::client::{Client, DemandSender};
use pitwall_core::protocol::{ViewDemand, own_uid, socket_path};
use pitwall_core::scheduler::own_use;
use pitwall_core::terminal::Patience;
use ratatui::backend::CrosstermBackend;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::config::{Change, Config, ThemeChoice};
use actions::StopPlan;
use cost::Meter;
use display::Display;
use errands::{Errand, Errands};
use graphics::Painter;
pub use history::History;
use pace::Pace;
use saving::{Saves, Saving};
use screens::World;
use shell::Shell;
use stopping::{Stopped, Stops};
use ui::Tier;
use ui::theme::{Depth, Look, Theme};

const ANSWER_WAIT: Duration = Duration::from_secs(1);
const NOTICE_AFTER: Duration = Duration::from_millis(300);

#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    Continue,
    Quit,
    Save(Change),
    Start(Errand),
    Stop(StopPlan),
}

#[derive(Default)]
struct Feed {
    snapshot: Option<Snapshot>,
    history: History,
    meter: Meter,
}

impl Feed {
    fn accept_if_new(&mut self, snapshot: Snapshot, pace: &mut Pace) -> bool {
        if self.snapshot.as_ref().map(|s| s.seq) == Some(snapshot.seq) {
            return false;
        }
        pace.news(self.snapshot.as_ref(), &snapshot, Instant::now());
        self.history.push(&snapshot);
        self.snapshot = Some(snapshot);
        true
    }

    fn world<'a>(&'a self, config: &'a Config) -> Option<World<'a>> {
        self.snapshot.as_ref().map(|snapshot| World {
            snapshot,
            history: &self.history,
            config,
            me: own_uid(),
        })
    }
}

enum Msg {
    Link(link::Update),
    Saves(saving::Step),
    Errands(errands::Step),
    Stopped(Stopped),
    Input(Event),
    Terminate,
}

fn restore_terminal() {
    let mut out = io::stdout();
    graphics::clear();
    let _ = execute!(
        out,
        EndSynchronizedUpdate,
        DisableMouseCapture,
        DisableFocusChange,
        Show
    );
    ratatui::restore();
}

fn look(choice: ThemeChoice) -> Look {
    match choice {
        ThemeChoice::RacingGreen => Look::RacingGreen,
        ThemeChoice::Paper => Look::Paper,
        ThemeChoice::Terminal => Look::Terminal,
    }
}

fn capture_mouse(on: bool) -> io::Result<()> {
    if on {
        execute!(io::stdout(), EnableMouseCapture)
    } else {
        execute!(io::stdout(), DisableMouseCapture)
    }
}

struct Line {
    wanted: link::Shared,
    sender: Option<DemandSender>,
}

impl Line {
    fn wanted(&self) -> std::sync::MutexGuard<'_, link::Wanted> {
        self.wanted.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&mut self, demand: ViewDemand) {
        let changed = std::mem::replace(&mut self.wanted().demand, demand) != demand;
        if let Some(sender) = self.sender.as_ref().filter(|_| changed) {
            let _ = sender.set(demand);
        }
    }
}

struct Work<E, S> {
    errands: Errands<E>,
    stops: Stops<S>,
}

pub fn run(config: &Config) -> crate::Result {
    let depth = Depth::detect(|name| std::env::var(name).ok());
    let mut shell = Shell::new(Theme::new(look(config.theme), depth), Tier::Standard);
    let demand = shell.demand();
    let watch = Client::connect(&config.daemon, config.path.as_deref())?.watch(demand)?;
    let wanted = Arc::new(Mutex::new(link::Wanted {
        socket: socket_path(),
        daemon: config.daemon.clone(),
        path: config.path.clone(),
        demand,
    }));
    let mut line = Line {
        sender: Some(watch.demand_sender()?),
        wanted: Arc::clone(&wanted),
    };
    let (tx, rx) = mpsc::channel();
    let feed_tx = tx.clone();
    link::spawn(watch, wanted, move |update| {
        feed_tx.send(Msg::Link(update)).is_ok()
    });
    let saves_tx = tx.clone();
    let mut saves = Saves::start(config, Arc::clone(&line.wanted), move |step| {
        saves_tx.send(Msg::Saves(step)).is_ok()
    });
    let errands_tx = tx.clone();
    let errands = Errands::new(Patience::default(), move |step| {
        let _ = errands_tx.send(Msg::Errands(step));
    });
    let stops_tx = tx.clone();
    let stops = Stops::new(socket_path(), move |stopped| {
        let _ = stops_tx.send(Msg::Stopped(stopped));
    });
    let mut work = Work { errands, stops };
    spawn_signals(tx.clone())?;

    let on_panic = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        on_panic(info);
    }));
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen)?;
    let mut display = Display::new(CrosstermBackend::new(io::stdout()));
    let mut painter = Painter::detect(config.graphics);
    shell.theme = Theme::new(look(config.theme), painter.depth(depth));
    let cleared = execute!(io::stdout(), Clear(ClearType::All));
    spawn_input(tx);
    let result = cleared
        .and_then(|()| execute!(io::stdout(), EnableFocusChange))
        .and_then(|()| capture_mouse(config.mouse))
        .map_err(Into::into)
        .and_then(|()| {
            event_loop(
                &mut display,
                &rx,
                &mut shell,
                &mut saves,
                &mut work,
                &mut painter,
                &mut line,
            )
        });
    drop(work.errands);
    let unsure = work.stops.leave();
    restore_terminal();
    shell.unread().for_each(say);
    if let Some(why) = unsure {
        say(why);
    }
    let finished = finish(&mut saves, &rx);
    if let (Err(_), Err(why)) = (&result, &finished) {
        say(why);
    }
    result.and(finished)
}

fn event_loop(
    display: &mut Display<CrosstermBackend<Stdout>>,
    rx: &Receiver<Msg>,
    shell: &mut Shell,
    saves: &mut Saves,
    work: &mut Work<
        impl Fn(errands::Step) + Clone + Send + 'static,
        impl Fn(Stopped) + Clone + Send + 'static,
    >,
    painter: &mut Painter,
    line: &mut Line,
) -> crate::Result {
    let mut feed = Feed::default();
    let mut pace = Pace::default();
    draw_synchronized(display, shell, &feed, &saves.config, painter, false)?;
    loop {
        let waits = [painter.wait(), pace.wait(Instant::now())];
        let first = match waits.into_iter().flatten().min() {
            None => Some(rx.recv()?),
            Some(left) => match rx.recv_timeout(left) {
                Err(RecvTimeoutError::Disconnected) => return Err(RecvError.into()),
                msg => msg.ok(),
            },
        };
        let mut dirty = first.is_none();
        let mut afresh = false;
        for msg in first.into_iter().chain(rx.try_iter()) {
            match msg {
                Msg::Link(link::Update::Snapshot(waiting)) => {
                    let Some(mut snapshot) = waiting.take() else {
                        continue;
                    };
                    snapshot.redact_emails(&saves.config.view);
                    let first = feed.snapshot.is_none();
                    let daemon = snapshot.pitwall.clone();
                    if feed.accept_if_new(*snapshot, &mut pace) {
                        shell.fed();
                        shell.cost = Some(feed.meter.read(&daemon, own_use(), Instant::now()));
                    }
                    if let Some(world) = feed.world(&saves.config).filter(|_| first) {
                        shell.greet(&world, first_time);
                        line.ask(shell.demand());
                    }
                }
                Msg::Link(link::Update::Down) => {
                    line.sender = None;
                    shell.online = false;
                    dirty = true;
                }
                Msg::Link(link::Update::Up(sender)) => {
                    let _ = sender.set(line.wanted().demand);
                    line.sender = Some(sender);
                    shell.online = true;
                    afresh = true;
                    painter.moved();
                    if let Some(saving) = saves.reconnected() {
                        shell.saved(saving, feed.world(&saves.config).as_ref());
                    }
                    dirty = true;
                }
                Msg::Saves(step) => {
                    let saving = saves.step(step);
                    let config = &saves.config;
                    shell.theme = Theme::new(look(config.theme), shell.theme.depth());
                    capture_mouse(config.mouse)?;
                    if let Some(saving) = saving {
                        shell.saved(saving, feed.world(config).as_ref());
                    }
                    line.ask(shell.demand());
                    dirty = true;
                }
                Msg::Errands(step) => {
                    if let Some(news) = work.errands.step(step) {
                        shell.told(news, feed.world(&saves.config).as_ref());
                        dirty = true;
                    }
                }
                Msg::Stopped(stopped) => {
                    work.stops.over();
                    shell.stopped(stopped);
                    dirty = true;
                }
                Msg::Link(link::Update::Lost(err)) => {
                    return Err(gave_up(&err).into());
                }
                Msg::Input(event) => {
                    pace.touched(Instant::now());
                    if matches!(event, Event::Resize(..)) {
                        painter.resized();
                    }
                    let (flow, changed) = shell.on_event(event, feed.world(&saves.config).as_ref());
                    dirty |= changed;
                    match flow {
                        Flow::Quit => return Ok(()),
                        Flow::Continue => {}
                        Flow::Save(change) => {
                            let saving = saves.save(change);
                            dirty = true;
                            shell.saved(saving, feed.world(&saves.config).as_ref());
                        }
                        Flow::Stop(plan) => {
                            work.stops.start(plan, &saves.config);
                            dirty = true;
                        }
                        Flow::Start(errand) => {
                            if let Some(news) = work.errands.start(errand) {
                                shell.told(news, feed.world(&saves.config).as_ref());
                            }
                            dirty = true;
                        }
                    }
                    line.ask(shell.demand());
                }
                Msg::Terminate => return Ok(()),
            }
        }
        if dirty || pace.is_due(Instant::now()) {
            draw_synchronized(display, shell, &feed, &saves.config, painter, afresh)?;
            pace.drawn();
            saves.seen();
        }
    }
}

fn say(what: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "pitwall: {what}");
}

fn finish(saves: &mut Saves, rx: &Receiver<Msg>) -> crate::Result {
    let asked = Instant::now();
    let (mut written, mut said) = (None, false);
    while saves.is_busy() {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Msg::Saves(step)) => drop(saves.step(step)),
            Err(RecvTimeoutError::Disconnected) => return Err(RecvError.into()),
            _ => {}
        }
        if saves.is_writing() {
            if !said && asked.elapsed() > NOTICE_AFTER {
                said = true;
                say("still saving your last choice (Ctrl-C twice stops waiting)");
            }
        } else if saves.is_busy()
            && written.get_or_insert_with(Instant::now).elapsed() > ANSWER_WAIT
        {
            let why = saves.failures().unwrap_or_else(|| {
                "your choice is saved, but pitwall's background helper had not taken it yet".into()
            });
            return Err(why.into());
        }
    }
    match saves.unseen() {
        Some(Saving::Failed(why)) => Err(why.into()),
        _ => Ok(()),
    }
}

fn first_time() -> bool {
    !pitwall_core::history::welcomed() && pitwall_core::history::mark_welcomed().is_ok()
}

fn draw_synchronized(
    display: &mut Display<CrosstermBackend<Stdout>>,
    shell: &mut Shell,
    feed: &Feed,
    config: &Config,
    painter: &mut Painter,
    afresh: bool,
) -> io::Result<()> {
    execute!(display.backend, BeginSynchronizedUpdate)?;
    if afresh {
        display.forget();
    }
    let mut cells = display.blank()?;
    shell.tier = painter.begin(&shell.theme);
    shell.draw(&mut cells, feed.world(config).as_ref());
    painter.keep_own_colors(&mut cells);
    display.show(&cells)?;
    painter.present(&mut display.backend, &cells, &shell.theme, &shell.under)?;
    execute!(display.backend, EndSynchronizedUpdate)?;
    shell.presented(feed.world(config).as_ref());
    Ok(())
}

fn spawn_signals(tx: Sender<Msg>) -> io::Result<()> {
    let mut signals = Signals::new([SIGTERM, SIGHUP, SIGINT])?;
    thread::spawn(move || {
        let mut pending = signals.forever();
        if pending.next().is_some() {
            let _ = tx.send(Msg::Terminate);
        }
        if let Some(signal) = pending.next() {
            restore_terminal();
            std::process::exit(128 + signal);
        }
    });
    Ok(())
}

fn spawn_input(tx: Sender<Msg>) {
    thread::spawn(move || {
        while let Ok(event) = crossterm::event::read() {
            if tx.send(Msg::Input(event)).is_err() {
                return;
            }
        }
    });
}

fn gave_up(err: &impl std::fmt::Display) -> String {
    [
        "its background helper stopped and did not come back.",
        "Run pitwall again. If that fails too, run: pitwall daemon --restart",
        &format!("What the system said: {err}"),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};

    use super::*;

    fn viewer(dir: &std::path::Path) -> (Saves, Sender<Msg>, Receiver<Msg>) {
        let mut config = Config::default();
        config.file = Some(dir.join("config.toml"));
        let wanted = link::Wanted {
            socket: dir.join("daemon.sock"),
            daemon: config.daemon.clone(),
            path: None,
            demand: Shell::new(Theme::new(Look::Paper, Depth::True), Tier::Standard).demand(),
        };
        let (tx, rx) = mpsc::channel();
        let steps = tx.clone();
        let send = move |step| steps.send(Msg::Saves(step)).is_ok();
        let saves = Saves::start(&config, Arc::new(Mutex::new(wanted)), send);
        (saves, tx, rx)
    }

    #[test]
    fn leaving_or_closing_the_window_waits_for_every_choice_to_reach_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let held = File::open(dir.path()).unwrap();
        held.lock().unwrap();
        let (mut saves, tx, rx) = viewer(dir.path());
        saves.save(Change::Mouse(false));
        saves.save(Change::Theme(ThemeChoice::Paper));
        tx.send(Msg::Terminate).unwrap();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            drop(held);
        });
        finish(&mut saves, &rx).unwrap();
        let text = fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert_eq!(text, "mouse = false\ntheme = \"paper\"\n");
    }

    #[test]
    fn leaving_says_when_the_last_choice_was_not_saved_or_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        let (mut saves, _tx, rx) = viewer(dir.path());
        saves.save(Change::Interval(Duration::ZERO));
        let why = finish(&mut saves, &rx).unwrap_err().to_string();
        assert!(why.contains("interval"), "{why}");
        saves.save(Change::Interval(Duration::from_secs(2)));
        let why = finish(&mut saves, &rx).unwrap_err().to_string();
        assert!(why.contains("saved, but"), "{why}");
    }

    #[test]
    fn leaving_does_not_call_a_rejected_choice_saved_while_the_daemon_is_silent() {
        let dir = tempfile::tempdir().unwrap();
        let (mut saves, _tx, rx) = viewer(dir.path());
        saves.save(Change::Interval(Duration::from_secs(2)));
        saves.save(Change::IdleExit(Duration::ZERO));
        let why = finish(&mut saves, &rx).unwrap_err().to_string();
        assert!(why.contains("idle_exit"), "{why}");
    }

    #[test]
    fn a_failure_that_no_frame_has_shown_is_told_on_the_way_out() {
        let dir = tempfile::tempdir().unwrap();
        let (mut saves, _tx, rx) = viewer(dir.path());
        saves.save(Change::Interval(Duration::ZERO));
        let Ok(Msg::Saves(step)) = rx.recv() else {
            panic!("the save ended")
        };
        assert!(matches!(saves.step(step), Some(Saving::Failed(_))));
        assert!(finish(&mut saves, &rx).is_err());
    }
}
