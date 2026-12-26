use ratatui::layout::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cols {
    Narrow,
    Medium,
    Wide,
    Large,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub cols: Cols,
    pub tall: bool,
    pub width: u16,
    pub height: u16,
}

impl Size {
    pub const MIN: (u16, u16) = (40, 12);

    pub fn of(width: u16, height: u16) -> Self {
        let cols = match width {
            0..80 => Cols::Narrow,
            80..120 => Cols::Medium,
            120..170 => Cols::Wide,
            _ => Cols::Large,
        };
        Self {
            cols,
            tall: height >= 55,
            width,
            height,
        }
    }

    pub fn too_small(&self) -> bool {
        self.width < Self::MIN.0 || self.height < Self::MIN.1
    }
}

pub fn top(area: Rect, rows: u16) -> (Rect, Rect) {
    let rows = rows.min(area.height);
    let (mut head, mut rest) = (area, area);
    head.height = rows;
    rest.y += rows;
    rest.height -= rows;
    (head, rest)
}

pub fn bottom(area: Rect, rows: u16) -> (Rect, Rect) {
    let (rest, tail) = top(area, area.height.saturating_sub(rows));
    (rest, tail)
}

pub fn left(area: Rect, cols: u16) -> (Rect, Rect) {
    let cols = cols.min(area.width);
    let (mut head, mut rest) = (area, area);
    head.width = cols;
    rest.x += cols;
    rest.width -= cols;
    (head, rest)
}

pub fn right(area: Rect, cols: u16) -> (Rect, Rect) {
    left(area, area.width.saturating_sub(cols))
}

pub fn row(area: Rect, index: u16) -> Rect {
    top(top(area, index).1, 1).0
}

pub fn columns(area: Rect, count: u16, gap: u16) -> Vec<Rect> {
    let count = count.max(1);
    let room = area.width.saturating_sub(gap * (count - 1));
    let (each, spare) = (room / count, room % count);
    let mut x = area.x;
    (0..count)
        .map(|i| {
            let width = each + u16::from(i < spare);
            let column = Rect { x, width, ..area };
            x += width + gap;
            column
        })
        .collect()
}

pub fn bands(area: Rect, count: u16, gap: u16) -> Vec<Rect> {
    let count = count.max(1);
    let room = area.height.saturating_sub(gap * (count - 1));
    let (each, spare) = (room / count, room % count);
    let mut y = area.y;
    (0..count)
        .map(|i| {
            let height = each + u16::from(i < spare);
            let band = Rect { y, height, ..area };
            y += height + gap;
            band
        })
        .collect()
}
