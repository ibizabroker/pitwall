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
use std::time::Instant;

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

use crate::config::{Config, ThemeChoice};
use actions::StopPlan;
use cost::Meter;
use display::Display;
use errands::{Errand, Errands};
use graphics::Painter;
pub use history::History;
use pace::Pace;
use screens::World;
use shell::Shell;
use stopping::{Stopped, Stops};
use ui::Tier;
use ui::theme::{Depth, Look, Theme};

#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    Continue,
    Quit,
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
                config,
                &mut shell,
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
    result
}

fn event_loop(
    display: &mut Display<CrosstermBackend<Stdout>>,
    rx: &Receiver<Msg>,
    config: &Config,
    shell: &mut Shell,
    work: &mut Work<
        impl Fn(errands::Step) + Clone + Send + 'static,
        impl Fn(Stopped) + Clone + Send + 'static,
    >,
    painter: &mut Painter,
    line: &mut Line,
) -> crate::Result {
    let mut feed = Feed::default();
    let mut pace = Pace::default();
    draw_synchronized(display, shell, &feed, config, painter, false)?;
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
                    snapshot.redact_emails(&config.view);
                    let daemon = snapshot.pitwall.clone();
                    if feed.accept_if_new(*snapshot, &mut pace) {
                        shell.cost = Some(feed.meter.read(&daemon, own_use(), Instant::now()));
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
                    dirty = true;
                }
                Msg::Errands(step) => {
                    if let Some(news) = work.errands.step(step) {
                        shell.told(news, feed.world(config).as_ref());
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
                    let (flow, changed) = shell.on_event(event, feed.world(config).as_ref());
                    dirty |= changed;
                    match flow {
                        Flow::Quit => return Ok(()),
                        Flow::Continue => {}
                        Flow::Stop(plan) => {
                            work.stops.start(plan, config);
                            dirty = true;
                        }
                        Flow::Start(errand) => {
                            if let Some(news) = work.errands.start(errand) {
                                shell.told(news, feed.world(config).as_ref());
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
            draw_synchronized(display, shell, &feed, config, painter, afresh)?;
            pace.drawn();
        }
    }
}

fn say(what: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "pitwall: {what}");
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
    shell.presented();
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
