mod encode;
mod headline;
mod painter;
mod plot;
mod probe;
mod raster;
mod scene;
mod wire;

#[cfg(test)]
mod model;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::config::GraphicsChoice;
use ratatui::layout::Rect;

pub use headline::can_draw;
pub use painter::Painter;
pub use plot::{Mark, TINT};

use encode::Packer;
use probe::Terminal;
use raster::Rgb;
use scene::{Image, Scene, Tile};
use wire::Placement;

const SETTLE: Duration = Duration::from_millis(100);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static TINTED: AtomicBool = AtomicBool::new(false);

pub fn clear() {
    clear_on(&mut io::stdout().lock());
}

fn clear_on(out: &mut impl Write) {
    let mut bytes = Vec::new();
    if ACTIVE.swap(false, Ordering::SeqCst) {
        bytes.extend_from_slice(wire::CLEAR);
    }
    if TINTED.swap(false, Ordering::SeqCst) {
        bytes.extend_from_slice(wire::RESET_BACKGROUND);
    }
    if !bytes.is_empty() {
        let _ = out.write_all(&bytes).and_then(|()| out.flush());
    }
}

struct Shown {
    id: u32,
    image: Image,
    pixels: u64,
}

struct Placed {
    id: u32,
    placement: u32,
    at: Placement,
}

struct Graphics {
    terminal: Terminal,
    shown: Vec<Shown>,
    placed: Vec<Placed>,
    stale: Option<BTreeSet<u32>>,
    unsettled_until: Option<Instant>,
    page: Option<Rgb>,
}

impl Graphics {
    pub fn detect(choice: GraphicsChoice) -> Option<Graphics> {
        let terminal = probe::ask(choice)?;
        ACTIVE.store(true, Ordering::SeqCst);
        Some(Graphics::new(terminal))
    }

    fn new(terminal: Terminal) -> Graphics {
        Graphics {
            terminal,
            shown: Vec::new(),
            placed: Vec::new(),
            stale: None,
            unsettled_until: None,
            page: None,
        }
    }

    pub fn resized(&mut self) {
        let size = crossterm::terminal::window_size().ok();
        let cell = size.and_then(|s| probe::cell_of((s.width, s.height), (s.columns, s.rows)));
        self.resized_to(cell, Instant::now());
    }

    fn resized_to(&mut self, cell: Option<(u16, u16)>, now: Instant) {
        self.terminal.cell = cell.unwrap_or(self.terminal.cell);
        self.moved();
        self.unsettled_until = Some(now + SETTLE);
    }

    pub fn moved(&mut self) {
        self.placed.clear();
        let ids = self.shown.drain(..).map(|shown| shown.id);
        self.stale.get_or_insert_default().extend(ids);
    }

    pub fn wait(&self) -> Option<Duration> {
        let settled = self.unsettled_until?;
        Some(settled.saturating_duration_since(Instant::now()))
    }

    pub fn scene(&mut self, screen: Rect) -> Option<Scene> {
        self.scene_at(screen, Instant::now())
    }

    fn scene_at(&mut self, screen: Rect, now: Instant) -> Option<Scene> {
        if self.unsettled_until.is_some_and(|settled| now < settled) {
            return None;
        }
        self.unsettled_until = None;
        Some(Scene::new(
            screen,
            self.terminal.habits.under_text,
            self.terminal.cell,
        ))
    }

    pub fn present(
        &mut self,
        scene: Option<Scene>,
        page: Option<Rgb>,
        out: &mut impl Write,
    ) -> io::Result<()> {
        let bytes = self.frame(scene, page);
        let _lock = io::stdout().lock();
        if !ACTIVE.load(Ordering::SeqCst) {
            return Ok(());
        }
        TINTED.store(self.page.is_some(), Ordering::SeqCst);
        out.write_all(&bytes)
    }

    fn frame(&mut self, scene: Option<Scene>, page: Option<Rgb>) -> Vec<u8> {
        let mut bytes = self.repaint_page(page);
        let scene = scene.unwrap_or_else(|| Scene::new(Rect::ZERO, false, (0, 0)));
        self.changes(scene, &mut bytes);
        bytes
    }

    fn repaint_page(&mut self, page: Option<Rgb>) -> Vec<u8> {
        let mut out = Vec::new();
        if page != self.page {
            match page {
                Some(color) => wire::set_background(&mut out, color),
                None => out.extend_from_slice(wire::RESET_BACKGROUND),
            }
            self.page = page;
        }
        out
    }

    fn changes(&mut self, scene: Scene, out: &mut Vec<u8>) {
        if let Some(ids) = self.stale.take() {
            for id in ids {
                wire::free(out, id);
            }
        }
        out.extend_from_slice(b"\x1b7");
        let start = out.len();
        let (ids, gone) = self.show_images(scene.images, &scene.tiles, out);
        self.place_tiles(&scene.tiles, &ids, &gone, out);
        for id in gone {
            wire::free(out, id);
        }
        if out.len() > start {
            out.extend_from_slice(b"\x1b8");
        } else {
            out.truncate(start - 2);
        }
    }

    fn show_images(
        &mut self,
        images: Vec<Image>,
        tiles: &[Tile],
        out: &mut Vec<u8>,
    ) -> (Vec<u32>, BTreeSet<u32>) {
        let mut old = std::mem::take(&mut self.shown);
        let mut taken: Vec<u32> = old.iter().map(|shown| shown.id).collect();
        let mut ids = vec![0; images.len()];
        let mut new = Vec::new();
        for (at, image) in images.into_iter().enumerate() {
            if !tiles.iter().any(|tile| tile.image == at) {
                continue;
            }
            match old.iter().position(|shown| shown.image == image) {
                Some(index) => {
                    ids[at] = old[index].id;
                    self.shown.push(old.swap_remove(index));
                }
                None => new.push((at, image)),
            }
        }
        let Terminal { cell, format, .. } = self.terminal;
        let mut packer = None;
        for (at, image) in new {
            let packer = packer.get_or_insert_with(|| Packer::new(format));
            let size = image.size(cell);
            let packed = packer.pack(size, |canvas| image.draw(cell, canvas));
            let pixels = BuildHasherDefault::<DefaultHasher>::default().hash_one((size, &packed));
            let same = |shown: &&Shown| shown.pixels == pixels;
            let known = old.iter().chain(&self.shown).find(same);
            let id = known.map(|shown| shown.id).unwrap_or_else(|| {
                let id = (1..).find(|id| !taken.contains(id)).unwrap_or(1);
                taken.push(id);
                wire::upload(out, id, size, &packed, format);
                id
            });
            ids[at] = id;
            self.shown.push(Shown { id, image, pixels });
        }
        let unused = |id: &u32| self.shown.iter().all(|shown| shown.id != *id);
        let gone: BTreeSet<u32> = old.iter().map(|shown| shown.id).filter(unused).collect();
        (ids, gone)
    }

    fn place_tiles(
        &mut self,
        tiles: &[Tile],
        ids: &[u32],
        gone: &BTreeSet<u32>,
        out: &mut Vec<u8>,
    ) {
        let Terminal { cell, habits, .. } = self.terminal;
        let mut old = std::mem::take(&mut self.placed);
        let mut fresh = Vec::new();
        for tile in tiles {
            let (source, area) = (tile.source, tile.area);
            let at = Placement {
                source: [
                    source.x.saturating_mul(cell.0),
                    source.y.saturating_mul(cell.1),
                    source.width.saturating_mul(cell.0),
                    source.height.saturating_mul(cell.1),
                ],
                area: [area.x, area.y, area.width, area.height],
                under_text: habits.under_text,
            };
            let id = ids[tile.image];
            let Some(index) = old.iter().position(|p| p.id == id && p.at == at) else {
                fresh.push((id, at));
                continue;
            };
            let kept = old.swap_remove(index);
            if !habits.survives_text {
                wire::place(out, id, kept.placement, &at);
            }
            self.placed.push(kept);
        }
        for (id, at) in fresh {
            let same_image = self.placed.iter().chain(&old).filter(|p| p.id == id);
            let placement = same_image.map(|p| p.placement).max().unwrap_or(0) + 1;
            wire::place(out, id, placement, &at);
            self.placed.push(Placed { id, placement, at });
        }
        for placed in old.iter().filter(|p| !gone.contains(&p.id)) {
            wire::remove(out, placed.id, placed.placement);
        }
    }
}
