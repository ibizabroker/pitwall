use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use pitwall_core::protocol::ViewDemand;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::Flow;
use super::actions::Action;
use super::cost::OwnCost;
use super::screens::{Overlay, Screen, Screens, View, World, words};
use super::ui::hit::{HitMap, Memory, Pointer};
use super::ui::{
    Cols, Fill, Size, Tab, Theme, Tier, Tone, Ui, Underlay, layout, page_rows, tabs_width,
};

const PAGE: &str = "page";
pub const WAITING: &str = "Waiting for the first reading…";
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
    pub focused: bool,
    pub online: bool,
    pub cost: Option<OwnCost>,
    pub theme: Theme,
    pub tier: Tier,
    pub under: Vec<Underlay>,
    screen: Rect,
    layout: Layout,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Fresh,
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
            focused: true,
            online: true,
            cost: None,
            theme,
            tier,
            under: Vec::new(),
            screen: Rect::default(),
            layout: Layout::Stale,
        }
    }

    fn top(&self) -> Screen {
        self.layers.last().copied().unwrap_or(Screen::Tab(self.tab))
    }

    pub fn demand(&self) -> ViewDemand {
        let demand = self.screens.demand(self.top());
        ViewDemand {
            focused: self.focused,
            processes: demand.processes,
            usage_visible: demand.usage,
        }
    }

    pub fn on_event(&mut self, event: Event, world: Option<&World>) -> (Flow, bool) {
        match event {
            Event::FocusGained => {
                self.focused = true;
            }
            Event::FocusLost => self.focused = false,
            Event::Resize(width, height) => {
                self.pointer.hover = None;
                self.pointer.pressed = None;
                self.memory.reveal = true;
                self.screen = Rect::new(0, 0, width, height);
                self.layout = Layout::Stale;
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let quit = key.code == KeyCode::Char('q') || is_interrupt(key);
                let world = self.usable(world);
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
            MouseEventKind::Down(MouseButton::Left) => {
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
                if self.usable(Some(world)).is_some() && self.memory.scroll(id) == before {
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
        self.scroll_page(if end { i16::MAX } else { i16::MIN });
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
            KeyCode::Char('q') => Action::Quit,
            KeyCode::Char(',') => Action::Open(Overlay::Settings),
            KeyCode::Char(c @ '1'..='5') => Action::Go(View::ALL[usize::from(c as u8 - b'1')].0),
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
        Screens::shown(Screen::Tab(view))
    }

    fn open(&mut self, screen: Screen) -> Option<Action> {
        self.layers.retain(|layer| *layer != screen);
        self.layers.push(screen);
        self.pointer.focus = None;
        self.scroll = 0;
        Some(Screens::shown(screen))
    }

    fn apply(&mut self, action: Action, world: &World) -> Flow {
        self.layout = Layout::Stale;
        let mut next = Some(action);
        while let Some(action) = next.take() {
            next = match action {
                Action::Nothing => None,
                Action::Quit => return Flow::Quit,
                Action::Go(view) => Some(self.go(view)),
                Action::Back => {
                    self.layers.pop();
                    self.pointer.focus = None;
                    self.scroll = 0;
                    None
                }
                Action::Open(overlay) if self.top() == overlay.into() => {
                    self.layers.pop();
                    None
                }
                Action::Open(overlay) => self.open(overlay.into()),
                local => self.screens.update(local, world).unwrap_or(None),
            };
        }
        Flow::Continue
    }

    pub fn draw(&mut self, buf: &mut Buffer, world: Option<&World>) {
        self.screen = buf.area;
        self.layout = Layout::Fresh;
        self.paint(buf, world);
        self.memory.reveal = false;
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
        let shown = self.top();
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
                }
            };
        }
        let mut ui = ui!(&mut *buf, self.tier);
        ui.fill(screen, Fill::Page);
        if size.too_small() {
            ui.paragraph(screen, TOO_SMALL, Tone::Ink);
            return;
        }
        let active = match shown {
            Screen::Tab(view) => View::ALL.iter().position(|(v, _)| *v == view),
            _ => None,
        };
        if let Some(row) = chrome.says.filter(|_| !self.online) {
            ui.text(row, RECONNECTING, Tone::Mute);
        }
        header(&mut ui, &chrome, active, &tabs, shown, self.online);
        let own = world.zip(self.cost);
        footer(&mut ui, chrome.footer, self.online, own);
        let Some(world) = world else {
            ui.text(layout::row(chrome.body, 0), WAITING, Tone::Mute);
            return;
        };
        let body = chrome.body;
        ui.hits.wheel(body, PAGE);
        let (from, under_from) = (ui.hits.mark(), ui.under.len());
        let tall = Rect::new(0, 0, body.width, body.height.max(page_rows(size.cols)));
        let mut canvas = Buffer::empty(tall);
        let mut page = ui!(&mut canvas, self.tier);
        page.fill(tall, Fill::Page);
        let view = Rect {
            height: body.height,
            ..tall
        };
        self.screens.draw(shown, &mut page, view, world);
        let content = page.extent.max(body.height);
        self.body_rows = body.height;
        self.scroll = self.scroll.min(content - body.height);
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
    }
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
    online: bool,
) {
    let narrow = ui.size.cols == Cols::Narrow;
    let links = [Tab {
        label: "Settings",
        badge: None,
        action: Action::Open(Overlay::Settings),
    }];
    let links_wide = 10;
    let beside = chrome.header.width.saturating_sub(links_wide + 1);
    let brand = if narrow || beside >= 9 + tabs_width(like) {
        9
    } else {
        0
    };
    let (left, links_at) = layout::right(chrome.header, links_wide);
    let (brand_at, rest) = layout::left(left, brand);
    if narrow && !online && chrome.says.is_none() {
        ui.text(left, RECONNECTING, Tone::Mute);
    } else {
        ui.text(brand_at, "pitwall", Tone::Flag.bold());
    }
    let on = (page == Screen::Settings).then_some(0);
    if !narrow {
        ui.tabs_like(layout::right(rest, 1).0, tabs, like, active);
    } else if chrome.footer.height > 1 {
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
    } else {
        ui.tabs_like(chrome.footer, tabs, like, active);
    }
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

fn footer(ui: &mut Ui, area: Rect, online: bool, own: Option<(&World, OwnCost)>) {
    if ui.size.cols == Cols::Narrow {
        return;
    }
    let own = own.map(|(world, cost)| {
        let hint = crate::tui::ui::text::width(HINTS[2]) + 2;
        own_use(world, cost, area.width.saturating_sub(hint))
    });
    let own_width = own.as_deref().map_or(0, crate::tui::ui::text::width);
    let (left, right) = layout::right(area, own_width.min(area.width));
    if let Some(own) = &own {
        ui.right(right, own, Tone::Mute);
    }
    let left = layout::right(left, 2).0;
    if !online {
        ui.text(left, RECONNECTING, Tone::Mute);
        return;
    }
    let fits = |hint: &&&str| crate::tui::ui::text::width(hint) <= left.width;
    let hint = HINTS.iter().find(fits).unwrap_or(&HINTS[3]);
    ui.text(left, hint, Tone::Mute);
}

#[cfg(test)]
mod tests;
