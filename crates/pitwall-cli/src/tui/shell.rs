use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use pitwall_core::protocol::ViewDemand;
use pitwall_core::snapshot::ProcKey;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::Flow;
use super::actions::{self, Action};
use super::cost::OwnCost;
use super::errands::{Errand, News, Stage};
use super::saving::Saving;
use super::screens::{
    Overlay, Screen, Screens, View, World, activity, agents, processes, session, settings, words,
};
use super::stopping::Stopped;
use super::ui::hit::{HitMap, Memory, OnEdit, Pointer};
use super::ui::{
    Cols, Fill, Kind, Size, Tab, TextEdit, Theme, Tier, Tone, Ui, Underlay, layout, page_rows,
    tabs_width,
};

const PAGE: &str = "page";
const SAVING: &str = "Saving…";
pub const WAITING: &str = "Waiting for the first reading…";
const ARMING: Duration = Duration::from_millis(600);
const READING: Duration = Duration::from_secs(1);
const SETTLING: Duration = Duration::from_millis(300);
pub const RECONNECTING: &str = "Reconnecting…";
const TOO_SMALL: &str = "pitwall needs more room: at least 40 columns and 12 rows.";

pub struct Shell {
    tab: View,
    layers: Vec<Screen>,
    pub screens: Screens,
    pointer: Pointer,
    hits: HitMap,
    memory: Memory,
    scroll: u16,
    body_rows: u16,
    told_in_sight: bool,
    pub focused: bool,
    pub online: bool,
    unseen: bool,
    pub cost: Option<OwnCost>,
    pub theme: Theme,
    pub tier: Tier,
    notice: Option<String>,
    news: Option<(News, Seen)>,
    pub under: Vec<Underlay>,
    screen: Rect,
    layout: Layout,
    resume: Option<Action>,
    ended: Vec<Ended>,
    settled_at: Instant,
    armed_at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Fresh,
    Typed,
    Stale,
}

struct Chrome {
    header: Rect,
    body: Rect,
    says: Option<Rect>,
    footer: Rect,
}

fn is_roomy(screen: Rect) -> bool {
    screen.height >= 30
}

fn is_narrow(screen: Rect) -> bool {
    Size::of(screen.width, screen.height).cols == Cols::Narrow
}

impl Chrome {
    fn of(screen: Rect, tab_rows: u16) -> Self {
        let margin = if screen.width < 80 { 1 } else { 2 };
        let roomy = u16::from(is_roomy(screen));
        let inner = Rect {
            x: screen.x + margin,
            width: screen.width.saturating_sub(2 * margin),
            ..screen
        };
        let header = layout::row(inner, roomy);
        let (rest, footer) = layout::bottom(inner, tab_rows);
        let (rest, spare) = layout::bottom(rest, roomy);
        let body = layout::top(rest, 2 * roomy + 2).1;
        Self {
            header,
            body,
            says: (is_narrow(screen) && is_roomy(screen)).then_some(spare),
            footer,
        }
    }
}

struct Ended {
    keys: Vec<ProcKey>,
    said: String,
    seen: Seen,
}

#[derive(Default)]
struct Seen(Option<Instant>);

impl Seen {
    fn after_a_frame(&mut self, in_sight: bool) {
        self.0 = in_sight.then(|| self.0.unwrap_or_else(Instant::now));
    }

    fn is_read(&self) -> bool {
        self.0.is_some_and(|since| since.elapsed() >= READING)
    }
}

impl Shell {
    pub fn new(theme: Theme, tier: Tier) -> Self {
        Self {
            tab: View::Machine,
            layers: Vec::new(),
            screens: Screens::default(),
            pointer: Pointer::default(),
            hits: HitMap::default(),
            memory: Memory::default(),
            scroll: 0,
            body_rows: 0,
            told_in_sight: false,
            focused: true,
            online: true,
            unseen: false,
            cost: None,
            theme,
            tier,
            notice: None,
            news: None,
            under: Vec::new(),
            screen: Rect::default(),
            layout: Layout::Stale,
            resume: None,
            armed_at: Instant::now(),
            ended: Vec::new(),
            settled_at: Instant::now(),
        }
    }

    fn top(&self) -> Screen {
        self.layers.last().copied().unwrap_or(Screen::Tab(self.tab))
    }

    fn page(&self) -> Screen {
        let pages = self.layers.iter().rev().find(|layer| !layer.is_dialog());
        pages.copied().unwrap_or(Screen::Tab(self.tab))
    }

    pub fn demand(&self) -> ViewDemand {
        let page = self.screens.demand(self.page());
        let open = self.screens.demand(self.top());
        ViewDemand {
            focused: self.focused,
            processes: page.processes.max(open.processes),
            usage_visible: page.usage || open.usage,
        }
    }

    pub fn on_event(&mut self, event: Event, world: Option<&World>) -> (Flow, bool) {
        match event {
            Event::FocusGained => {
                self.focused = true;
                self.unseen = true;
            }
            Event::FocusLost => self.focused = false,
            Event::Resize(width, height) => {
                self.pointer.hover = None;
                self.pointer.pressed = None;
                self.memory.reveal = true;
                self.screen = Rect::new(0, 0, width, height);
                self.layout = Layout::Stale;
            }
            Event::Key(key) if self.settling() && !is_interrupt(key) => {
                return (Flow::Continue, false);
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let quit = key.code == KeyCode::Char('q') || is_interrupt(key);
                let more_text = self.layout == Layout::Typed && self.types_on(key);
                let world = match more_text {
                    true => self.fits(world),
                    false => self.usable(world),
                };
                return match world {
                    Some(world) => (self.on_key(key, world), true),
                    None if quit => (Flow::Quit, false),
                    None => (Flow::Continue, false),
                };
            }
            Event::Mouse(mouse) => {
                let Some(world) = self.usable(world) else {
                    return (Flow::Continue, false);
                };
                return self.on_mouse(mouse, world);
            }
            _ => return (Flow::Continue, false),
        }
        (Flow::Continue, true)
    }

    fn fits<'w>(&self, world: Option<&'w World<'w>>) -> Option<&'w World<'w>> {
        world.filter(|_| !Size::of(self.screen.width, self.screen.height).too_small())
    }

    fn usable<'w>(&mut self, world: Option<&'w World<'w>>) -> Option<&'w World<'w>> {
        let world = self.fits(world)?;
        if self.layout != Layout::Fresh {
            self.draw(&mut Buffer::empty(self.screen), Some(world));
        }
        Some(world)
    }

    fn focused_field(&self) -> Option<OnEdit> {
        let focus = self.pointer.focus.as_ref()?;
        self.hits.find(focus)?.edit
    }

    fn types_on(&self, key: KeyEvent) -> bool {
        is_typing(key) && self.focused_field().is_some()
    }

    fn type_in(&mut self, edit: Action, world: &World) -> Flow {
        match self.screens.update(edit, world) {
            Ok(None) => {
                self.put_notice_away();
                self.layout = Layout::Typed;
                Flow::Continue
            }
            Ok(Some(next)) | Err(next) => self.apply(next, world),
        }
    }

    fn on_mouse(&mut self, mouse: MouseEvent, world: &World) -> (Flow, bool) {
        let over = self.hits.at(mouse.column, mouse.row);
        let action = over.map(|target| target.action.clone());
        match mouse.kind {
            MouseEventKind::Moved | MouseEventKind::Drag(_) => {
                let hover = action.filter(|action| *action != Action::Nothing);
                let changed = hover != self.pointer.hover;
                self.pointer.hover = hover;
                (Flow::Continue, changed)
            }
            MouseEventKind::Down(MouseButton::Left) if !self.settling() => {
                self.pointer.pressed = action;
                (Flow::Continue, self.pointer.pressed.is_some())
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let pressed = self.pointer.pressed.take();
                let Some(action) = action.filter(|action| Some(action) == pressed.as_ref()) else {
                    return (Flow::Continue, pressed.is_some());
                };
                if self.hits.order().contains(&&action) {
                    self.pointer.focus = Some(action.clone());
                }
                (self.apply(action, world), true)
            }
            MouseEventKind::ScrollDown => (Flow::Continue, self.wheel(mouse, 3, world)),
            MouseEventKind::ScrollUp => (Flow::Continue, self.wheel(mouse, -3, world)),
            _ => (Flow::Continue, false),
        }
    }

    fn wheel(&mut self, mouse: MouseEvent, rows: i16, world: &World) -> bool {
        match self.hits.wheel_at(mouse.column, mouse.row) {
            Some(PAGE) => self.scroll_page(rows),
            Some(id) => {
                let before = self.memory.scroll(id);
                self.memory.wheel(id, isize::from(rows));
                self.layout = Layout::Stale;
                if !self.top().is_dialog()
                    && self.usable(Some(world)).is_some()
                    && self.memory.scroll(id) == before
                {
                    self.scroll_page(rows);
                }
            }
            None => return false,
        }
        true
    }

    fn scroll_page(&mut self, rows: i16) {
        self.scroll = self.scroll.saturating_add_signed(rows);
        self.layout = Layout::Stale;
    }

    fn jump_to_edge(&mut self, end: bool) {
        if let Some((_, id)) = self.hits.list(PAGE) {
            self.memory.set_scroll(id, if end { usize::MAX } else { 0 });
        }
        let page = !self.top().is_dialog();
        self.scroll_page(match (page, end) {
            (false, _) => 0,
            (true, true) => i16::MAX,
            (true, false) => i16::MIN,
        });
    }

    fn turn_page(&mut self, down: bool, world: &World) {
        let signed = |rows: u16| {
            let rows = i16::try_from(rows).unwrap_or(i16::MAX);
            if down { rows } else { -rows }
        };
        let before = self.scroll;
        self.scroll_page(signed(self.body_rows.saturating_sub(2)));
        if self.usable(Some(world)).is_none() || self.scroll != before {
            return;
        }
        if let Some((rows, id)) = self.hits.list(PAGE) {
            self.memory.wheel(id, signed(rows.saturating_sub(1)).into());
            self.layout = Layout::Stale;
        }
    }

    fn on_key(&mut self, key: KeyEvent, world: &World) -> Flow {
        if is_interrupt(key) {
            return Flow::Quit;
        }
        let focused = self.focused_field();
        let dialog = || self.hits.field().filter(|_| self.top().is_dialog());
        match key.code {
            KeyCode::Enter => {
                if let Some(on_edit) = focused {
                    return self.apply(on_edit(TextEdit::Submit), world);
                }
            }
            KeyCode::Char(_) | KeyCode::Backspace => {
                if let Some(on_edit) = focused.or_else(dialog) {
                    let Some(edit) = text_edit(key) else {
                        return Flow::Continue;
                    };
                    if focused.is_some() {
                        return self.type_in(on_edit(edit), world);
                    }
                    self.pointer.focus = Some(on_edit(TextEdit::Focus));
                    return self.apply(on_edit(edit), world);
                }
            }
            _ => {}
        }
        let global = !self.top().is_dialog();
        let action = match key.code {
            KeyCode::Tab | KeyCode::Down | KeyCode::Right | KeyCode::Char('j') => {
                return self.step(true, world);
            }
            KeyCode::BackTab | KeyCode::Up | KeyCode::Left | KeyCode::Char('k') => {
                return self.step(false, world);
            }
            KeyCode::PageDown | KeyCode::PageUp => {
                self.turn_page(key.code == KeyCode::PageDown, world);
                return Flow::Continue;
            }
            KeyCode::Home | KeyCode::End => {
                self.jump_to_edge(key.code == KeyCode::End);
                return Flow::Continue;
            }
            KeyCode::Enter | KeyCode::Char(' ') => match self.pointer.focus.clone() {
                Some(focus) if self.hits.find(&focus).is_some() => focus,
                _ => return Flow::Continue,
            },
            KeyCode::Esc => Action::Back,
            KeyCode::Char('q') if global => Action::Quit,
            KeyCode::Char('/') if global => Action::Open(Overlay::Search),
            KeyCode::Char('?') if global => Action::Open(Overlay::Welcome),
            KeyCode::Char(',') if global => Action::Open(Overlay::Settings),
            KeyCode::Char(c @ '1'..='5') if global => {
                Action::Go(View::ALL[usize::from(c as u8 - b'1')].0)
            }
            _ => return Flow::Continue,
        };
        self.apply(action, world)
    }

    fn step(&mut self, forward: bool, world: &World) -> Flow {
        self.pointer.focus = self.hits.step(self.pointer.focus.as_ref(), forward);
        self.memory.reveal = true;
        self.layout = Layout::Stale;
        let _ = self.usable(Some(world));
        let focus = self.pointer.focus.as_ref();
        if let Some((y, height)) = focus.and_then(|f| self.hits.find(f)).and_then(|t| t.home) {
            let last = (y + height).saturating_sub(self.body_rows);
            self.scroll = self.scroll.clamp(last.min(y), y);
            self.layout = Layout::Stale;
        }
        Flow::Continue
    }

    fn go(&mut self, view: View) -> Action {
        self.tab = view;
        self.layers.clear();
        self.pointer.focus = None;
        self.scroll = 0;
        self.unseen = true;
        Screens::shown(Screen::Tab(view))
    }

    fn open(&mut self, screen: Screen) -> Option<Action> {
        self.layers
            .retain(|layer| !layer.is_dialog() && *layer != screen);
        self.layers.push(screen);
        let before = self.pointer.focus.take();
        if screen.is_dialog() {
            self.resume = before;
        }
        if screen == Screen::Stop {
            self.armed_at = Instant::now() + ARMING;
        }
        self.scroll = 0;
        Some(Screens::shown(screen))
    }

    pub fn greet(&mut self, world: &World, first_time: impl FnOnce() -> bool) {
        if self.layers.is_empty() && first_time() {
            let _ = self.apply(Action::Open(Overlay::Welcome), world);
            self.pointer.focus = Some(Action::Back);
        }
    }

    fn put_notice_away(&mut self) {
        self.notice = None;
        self.ended.retain(|ended| !ended.seen.is_read());
        let covers = is_narrow(self.screen) && !is_roomy(self.screen);
        self.news.take_if(|(news, seen)| match news.is_busy() {
            true => covers && seen.0.is_some(),
            false => seen.is_read(),
        });
    }

    fn apply(&mut self, action: Action, world: &World) -> Flow {
        self.put_notice_away();
        self.layout = Layout::Stale;
        let mut next = Some(action);
        while let Some(action) = next.take() {
            next = match action {
                Action::Nothing => None,
                Action::Quit => return Flow::Quit,
                Action::Go(View::Activity) if self.top() == Screen::Tab(View::Activity) => {
                    self.scroll = 0;
                    self.memory.set_scroll(activity::LIST, 0);
                    None
                }
                Action::Go(view) => Some(self.go(view)),
                Action::ShowApp(name) => {
                    let shown = self.go(View::Processes);
                    let _ = self.screens.update(shown, world);
                    Some(Action::Processes(processes::Msg::Only(name)))
                }
                Action::Back if self.layers.is_empty() && self.tab == View::Processes => {
                    Some(Action::Processes(processes::Msg::Close))
                }
                Action::Back => {
                    let closed = self.layers.pop();
                    let dialog = closed.is_some_and(|screen| screen.is_dialog());
                    self.pointer.focus = self.resume.take().filter(|_| dialog);
                    self.scroll = 0;
                    let busy = self.screens.stop.busy.as_ref();
                    if let Some(plan) = busy.filter(|_| closed == Some(Screen::Stop)) {
                        self.notice = Some(format!("{}…", super::screens::stop::stopping(plan)));
                    }
                    None
                }
                Action::Open(overlay) if self.top() == overlay.into() => {
                    self.layers.pop();
                    None
                }
                Action::Open(overlay) => self.open(overlay.into()),
                Action::Session(agent) => {
                    self.screens.session.agent = Some(agent);
                    self.open(Screen::Session)
                }
                Action::Save(change) => {
                    self.screens.settings.asked_for(&change);
                    return Flow::Save(change);
                }
                Action::Jump(agent) => {
                    if self.top().is_dialog() {
                        self.layers.pop();
                        self.pointer.focus = self.resume.take();
                    }
                    let target = actions::terminal(world.snapshot, agent);
                    return Flow::Start(Errand::Jump(agent, target));
                }
                Action::Visit(agent, port, browser) => {
                    return Flow::Start(Errand::Visit {
                        agent,
                        port,
                        browser,
                    });
                }
                Action::AskStop(roots) => match actions::plan(world.me, world.snapshot, &roots) {
                    Some(plan) => {
                        self.screens.stop.plan = Some(plan);
                        self.memory.set_scroll("stop", 0);
                        self.open(Screen::Stop)
                    }
                    None => {
                        let why = actions::nothing_to_stop(world.me, world.snapshot, &roots);
                        self.notice = Some(why.into());
                        None
                    }
                },
                Action::Stop(plan) => {
                    let stop = &mut self.screens.stop;
                    let armed = Instant::now() >= self.armed_at;
                    if self.layers.last() == Some(&Screen::Stop) && armed && stop.busy.is_none() {
                        stop.busy = Some(plan.clone());
                        self.pointer.focus = None;
                        return Flow::Stop(plan);
                    }
                    None
                }
                local => {
                    if matches!(local, Action::Limits(_)) {
                        (self.scroll, self.pointer.focus) = (0, None);
                    }
                    if local == Action::Agents(agents::Msg::CloseResult) {
                        self.news = None;
                    }
                    if let Action::Activity(activity::Msg::Shown | activity::Msg::Only(_)) = local {
                        self.memory.set_scroll(activity::LIST, 0);
                    }
                    self.screens.update(local, world).unwrap_or(None)
                }
            };
        }
        if !self.layers.contains(&Screen::Stop) {
            self.screens.stop.plan = None;
        }
        Flow::Continue
    }

    fn tell(&mut self, saving: &Saving) {
        let waits = self.notice.as_deref() == Some(SAVING);
        if self.top() != Overlay::Settings.into() {
            if let Saving::Failed(why) = saving {
                self.notice = Some(why.clone());
            }
            return;
        }
        let hidden = self.scroll > 0;
        match saving {
            Saving::Busy if hidden => self.notice = Some(SAVING.into()),
            Saving::Done if hidden || waits => self.notice = Some("✓ Saved".into()),
            Saving::Failed(_) => {
                self.scroll = 0;
                self.notice = self.notice.take().filter(|_| !waits);
            }
            Saving::Busy | Saving::Done => {}
        }
    }

    pub fn saved(&mut self, saving: Saving, world: Option<&World>) {
        self.layout = Layout::Stale;
        self.tell(&saving);
        if let Some(world) = world {
            let _ = self
                .screens
                .update(Action::Settings(settings::Msg::Saved(saving)), world);
        }
    }

    pub fn stopped(&mut self, stopped: Stopped) {
        self.layout = Layout::Stale;
        let Stopped { plan, stage, said } = stopped;
        let stopping = format!("{}…", super::screens::stop::stopping(&plan));
        self.notice.take_if(|notice| *notice == stopping);
        let on_top = self.top() == Screen::Stop;
        let open = on_top && self.screens.stop.follows();
        self.screens.stop.busy = None;
        if on_top {
            self.armed_at = Instant::now() + ARMING;
        }
        if open {
            self.pointer.pressed = None;
            self.settled_at = Instant::now() + SETTLING;
        }
        let keys = plan.keys();
        self.ended
            .retain(|ended| !ended.keys.iter().any(|key| keys.contains(key)));
        if open && stage == Stage::Failed {
            self.screens.stop.said = Some(said);
            return;
        }
        if open {
            self.layers.pop();
            self.pointer.focus = self.resume.take();
            self.screens.stop.plan = None;
        }
        self.ended.push(Ended {
            keys,
            said,
            seen: Seen::default(),
        });
    }

    pub fn unread(&self) -> impl Iterator<Item = &str> {
        let unread = self.ended.iter().filter(|ended| !ended.seen.is_read());
        let failed = self.news.as_ref();
        let failed = failed.filter(|(news, seen)| news.stage == Stage::Failed && !seen.is_read());
        let in_dialog = self.screens.stop.said.as_ref();
        let in_dialog = in_dialog.filter(|_| self.top() == Screen::Stop);
        unread
            .map(|ended| &ended.said)
            .chain(in_dialog)
            .chain(failed.map(|(news, _)| &news.said))
            .map(String::as_str)
    }

    fn settling(&self) -> bool {
        Instant::now() < self.settled_at
    }

    pub fn told(&mut self, news: News, world: Option<&World>) {
        self.layout = Layout::Stale;
        if let Some(world) = world {
            for told in [
                Action::Agents(agents::Msg::Told(news.clone())),
                Action::OneSession(session::Msg::Told(news.clone())),
                Action::Activity(activity::Msg::Told(news.clone())),
            ] {
                let _ = self.screens.update(told, world);
            }
        }
        self.news = Some((news, Seen::default()));
    }

    fn footer_says(&self, world: Option<&World>) -> Option<String> {
        let news = self.news.as_ref().map(|(news, _)| news);
        let news = news.filter(|_| !self.told_in_sight).map(|news| {
            let session = world.and_then(|world| world.session(news.about.agent()));
            let name = session.map_or("That session".into(), words::session_name);
            let name = super::ui::text::fit(&name, self.screen.width / 3);
            format!("{name}: {}", news.said)
        });
        let ended = self.ended.last().map(|ended| &ended.said);
        match (self.notice.as_ref().or(ended), news) {
            (Some(notice), Some(news)) => Some(format!("{notice} {news}")),
            (notice, news) => notice.cloned().or(news),
        }
    }

    pub fn draw(&mut self, buf: &mut Buffer, world: Option<&World>) {
        self.screen = buf.area;
        self.layout = Layout::Fresh;
        let told_in_sight = self.told_in_sight;
        self.paint(buf, world);
        if self.told_in_sight != told_in_sight {
            self.paint(buf, world);
        }
        let lost = |focus: &Action| self.hits.find(focus).is_none();
        if self.top().is_dialog() && self.pointer.focus.as_ref().is_none_or(lost) {
            self.pointer.focus = self.hits.step(None, true);
            self.paint(buf, world);
        }
        self.memory.reveal = false;
    }

    pub fn fed(&mut self) {
        self.unseen = true;
    }

    pub fn presented(&mut self, world: Option<&World>) {
        let clear = self.focused
            && !self.top().is_dialog()
            && !Size::of(self.screen.width, self.screen.height).too_small();
        let footer = clear && self.notice.is_none();
        let first = footer && self.ended.is_empty();
        let on_page = clear && self.told_in_sight;
        if let Some((_, seen)) = &mut self.news {
            seen.after_a_frame(first || on_page);
        }
        self.news
            .take_if(|(news, seen)| on_page && !news.is_busy() && seen.is_read());
        let newest = self.ended.len().saturating_sub(1);
        for (at, ended) in self.ended.iter_mut().enumerate() {
            ended.seen.after_a_frame(footer && at == newest);
        }
        let in_front = self.focused
            && self.top() == Screen::Tab(View::Activity)
            && !Size::of(self.screen.width, self.screen.height).too_small()
            && self.scroll == 0
            && self.memory.scroll(activity::LIST) == 0
            && self.screens.activity.shows_all();
        if let Some(world) = world.filter(|_| self.unseen && in_front) {
            self.unseen = false;
            let seen = Action::Activity(activity::Msg::Seen);
            let _ = self.screens.update(seen, world);
        }
    }

    fn paint(&mut self, buf: &mut Buffer, world: Option<&World>) {
        self.hits.clear();
        self.under.clear();
        let (screen, size) = (buf.area, Size::of(buf.area.width, buf.area.height));
        let waiting = world.map_or(0, |world| world.snapshot.waiting().len());
        let tabs = [view_tabs(waiting), view_tabs(1)];
        let margins = if screen.width < 80 { 2 } else { 4 };
        let cramped = size.cols == Cols::Narrow
            && tabs_width(&tabs[1]) > screen.width.saturating_sub(margins);
        let chrome = Chrome::of(screen, 1 + u16::from(cramped));
        let (shown, top) = (self.page(), self.top());
        let mut says = self.footer_says(world);
        self.told_in_sight = false;
        let behind = match top.is_dialog() {
            true => Tier::Standard,
            false => self.tier,
        };
        macro_rules! ui {
            ($buf:expr, $tier:expr) => {
                Ui {
                    buf: $buf,
                    theme: &self.theme,
                    tier: $tier,
                    size,
                    hits: &mut self.hits,
                    pointer: &self.pointer,
                    memory: &mut self.memory,
                    under: &mut self.under,
                    extent: 0,
                    marks: Vec::new(),
                    told: None,
                }
            };
        }
        let mut ui = ui!(&mut *buf, behind);
        ui.fill(screen, Fill::Page);
        if size.too_small() {
            ui.paragraph(screen, TOO_SMALL, Tone::Ink);
            return;
        }
        let active = match shown {
            Screen::Tab(view) => View::ALL.iter().position(|(v, _)| *v == view),
            _ => None,
        };
        if let Some(row) = chrome.says {
            match says.take() {
                Some(says) => ui.text(row, &says, Tone::Flag.bold()),
                None if !self.online => ui.text(row, RECONNECTING, Tone::Mute),
                None => 0,
            };
        }
        header(
            &mut ui,
            &chrome,
            active,
            &tabs,
            shown,
            says.is_some(),
            self.online,
        );
        let own = world.zip(self.cost);
        footer(&mut ui, chrome.footer, says.as_deref(), self.online, own);
        let Some(world) = world else {
            ui.text(layout::row(chrome.body, 0), WAITING, Tone::Mute);
            return;
        };
        let body = chrome.body;
        ui.hits.wheel(body, PAGE);
        let (from, under_from) = (ui.hits.mark(), ui.under.len());
        let tall = Rect::new(0, 0, body.width, body.height.max(page_rows(size.cols)));
        let mut canvas = Buffer::empty(tall);
        let mut page = ui!(&mut canvas, behind);
        page.fill(tall, Fill::Page);
        let view = Rect {
            height: body.height,
            ..tall
        };
        self.screens.draw(shown, &mut page, view, world);
        let (content, told) = (page.extent.max(body.height), page.told);
        self.body_rows = body.height;
        self.scroll = self.scroll.min(content - body.height);
        let seen = self.scroll..=self.scroll + body.height;
        self.told_in_sight = told.is_some_and(|told| {
            !told.is_empty() && seen.contains(&told.top()) && seen.contains(&told.bottom())
        });
        for y in 0..body.height {
            for x in 0..body.width {
                buf[(body.x + x, body.y + y)] = std::mem::take(&mut canvas[(x, y + self.scroll)]);
            }
        }
        self.hits.place(from, body, self.scroll);
        let scroll = self.scroll;
        let under = self.under.split_off(under_from);
        self.under.push(Underlay::Page {
            area: body,
            scroll,
            under,
        });
        let mut ui = ui!(&mut *buf, self.tier);
        if content > body.height {
            let bar = Rect {
                x: body.right(),
                width: 1,
                ..body
            };
            let (at, rows) = (usize::from(scroll), usize::from(body.height));
            ui.scrollbar(bar, at, rows, usize::from(content));
        }
        if top.is_dialog() {
            self.screens.draw(top, &mut ui, screen, world);
        }
    }
}

fn is_typing(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char(_) | KeyCode::Backspace)
        && (key.modifiers - KeyModifiers::SHIFT).is_empty()
}

fn text_edit(key: KeyEvent) -> Option<TextEdit> {
    let KeyCode::Char(c) = key.code else {
        return (key.code == KeyCode::Backspace).then_some(TextEdit::Backspace);
    };
    let held = key.modifiers - KeyModifiers::SHIFT;
    if held.is_empty() {
        return Some(TextEdit::Insert(c));
    }
    if held == KeyModifiers::CONTROL {
        return match c.to_ascii_lowercase() {
            'u' => Some(TextEdit::Clear),
            'w' => Some(TextEdit::Word),
            _ => None,
        };
    }
    let composed = held.contains(KeyModifiers::ALT) && !c.is_ascii_alphanumeric();
    composed.then_some(TextEdit::Insert(c))
}

fn is_interrupt(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c')
}

const MOST_WAITING: usize = 99;

fn view_tabs(waiting: usize) -> Vec<Tab<'static>> {
    let tab = |(view, label): &(View, &'static str)| Tab {
        label,
        badge: (*view == View::Agents).then_some(waiting.min(MOST_WAITING)),
        action: Action::Go(*view),
    };
    View::ALL.iter().map(tab).collect()
}

fn header(
    ui: &mut Ui,
    chrome: &Chrome,
    active: Option<usize>,
    [tabs, like]: &[Vec<Tab>; 2],
    page: Screen,
    covered: bool,
    online: bool,
) {
    let narrow = ui.size.cols == Cols::Narrow;
    let full = ui.size.cols >= Cols::Wide;
    let (search, help) = if full {
        ("/ Search", "? Help")
    } else {
        ("/", "?")
    };
    let link = |label, overlay| Tab {
        label,
        badge: None,
        action: Action::Open(overlay),
    };
    let links = [
        link("Settings", Overlay::Settings),
        link(help, Overlay::Welcome),
    ];
    let (links_wide, search_wide) = if full { (19, 13) } else { (14, 4) };
    let beside = chrome
        .header
        .width
        .saturating_sub(links_wide + search_wide + 1);
    let brand = if narrow || beside >= 9 + tabs_width(like) {
        9
    } else {
        0
    };
    let (left, links_at) = layout::right(chrome.header, links_wide);
    let (left, search_at) = layout::right(left, search_wide);
    let (brand_at, rest) = layout::left(left, brand);
    if narrow && !online && chrome.says.is_none() {
        ui.text(left, RECONNECTING, Tone::Mute);
    } else {
        ui.text(brand_at, "pitwall", Tone::Flag.bold());
    }
    let on = match page {
        Screen::Settings => Some(0),
        Screen::Welcome => Some(1),
        _ => None,
    };
    if !narrow {
        ui.tabs_like(layout::right(rest, 1).0, tabs, like, active);
    } else if !covered && chrome.footer.height > 1 {
        let cut = tabs.len().min(3);
        let on = active.filter(|on| *on < cut);
        ui.tabs_like(
            layout::row(chrome.footer, 0),
            &tabs[..cut],
            &like[..cut],
            on,
        );
        let on = active.and_then(|on| on.checked_sub(cut));
        ui.tabs_like(
            layout::row(chrome.footer, 1),
            &tabs[cut..],
            &like[cut..],
            on,
        );
    } else if !covered {
        ui.tabs_like(chrome.footer, tabs, like, active);
    }
    let search_at = layout::right(search_at, 1).0;
    ui.button(
        search_at,
        search,
        Kind::Plain,
        Action::Open(Overlay::Search),
    );
    ui.tabs(links_at, &links, on);
}

const HINTS: [&str; 4] = [
    "Click anything. Or press ↑ ↓ to move, Enter to open, Esc to go back.",
    "Click anything, or use ↑ ↓, Enter and Esc.",
    "↑ ↓ move, Enter opens, Esc goes back.",
    "Enter opens, Esc goes back.",
];

fn own_use(world: &World, cost: OwnCost, room: u16) -> String {
    let (cpu, mem) = (world.processor(cost.cpu), words::memory(cost.mem));
    let place = world.place();
    let long = format!("pitwall itself: {cpu} of {place}'s processor, {mem}");
    if crate::tui::ui::text::width(&long) <= room {
        return long;
    }
    format!("pitwall itself: {cpu} of {place}, {mem}")
}

fn footer(
    ui: &mut Ui,
    area: Rect,
    notice: Option<&str>,
    online: bool,
    own: Option<(&World, OwnCost)>,
) {
    if ui.size.cols == Cols::Narrow {
        if let Some(notice) = notice {
            ui.hits.backdrop(area, Action::Nothing);
            ui.text(area, notice, Tone::Flag.bold());
        }
        return;
    }
    let own = own.filter(|_| notice.is_none()).map(|(world, cost)| {
        let hint = crate::tui::ui::text::width(HINTS[2]) + 2;
        own_use(world, cost, area.width.saturating_sub(hint))
    });
    let own_width = own.as_deref().map_or(0, crate::tui::ui::text::width);
    let (left, right) = layout::right(area, own_width.min(area.width));
    if let Some(own) = &own {
        ui.right(right, own, Tone::Mute);
    }
    let left = layout::right(left, 2).0;
    match notice {
        Some(notice) => ui.text(left, notice, Tone::Flag.bold()),
        None if !online => ui.text(left, RECONNECTING, Tone::Mute),
        None => {
            let fits = |hint: &&&str| crate::tui::ui::text::width(hint) <= left.width;
            let hint = HINTS.iter().find(fits).unwrap_or(&HINTS[3]);
            ui.text(left, hint, Tone::Mute)
        }
    };
}

#[cfg(test)]
mod tests;
