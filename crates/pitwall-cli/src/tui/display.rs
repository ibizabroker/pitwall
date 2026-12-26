use ratatui::backend::{Backend, ClearType};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

pub struct Display<B> {
    pub backend: B,
    shown: Buffer,
}

impl<B: Backend> Display<B> {
    pub fn new(backend: B) -> Display<B> {
        Display {
            backend,
            shown: Buffer::empty(Rect::ZERO),
        }
    }

    pub fn blank(&mut self) -> Result<Buffer, B::Error> {
        let area = Rect::from(self.backend.size()?);
        let blank = Buffer::empty(area);
        if area != self.shown.area {
            self.backend.clear_region(ClearType::All)?;
            self.shown = blank.clone();
        }
        Ok(blank)
    }

    pub fn show(&mut self, cells: &Buffer) -> Result<(), B::Error> {
        self.backend.draw(self.shown.diff_iter(cells))?;
        self.backend.hide_cursor()?;
        self.shown = cells.clone();
        Ok(())
    }

    pub fn forget(&mut self) {
        self.shown.reset();
        self.shown.set_style(self.shown.area, Modifier::HIDDEN);
    }
}

#[cfg(test)]
mod tests {
    use ratatui::backend::{CrosstermBackend, TestBackend};
    use ratatui::style::Style;

    use super::*;
    use crate::tui::screens::testing::with_world;
    use crate::tui::shell::Shell;
    use crate::tui::ui::Tier;
    use crate::tui::ui::theme::{Depth, Look, Theme};

    #[test]
    fn after_a_reconnect_every_cell_is_written_in_every_look() {
        with_world(|world| {
            for look in [Look::RacingGreen, Look::Paper, Look::Terminal] {
                let mut shell = Shell::new(Theme::new(look, Depth::True), Tier::Standard);
                let mut cells = Buffer::empty(Rect::new(0, 0, 132, 40));
                shell.draw(&mut cells, Some(world));
                let mut display = Display {
                    backend: CrosstermBackend::new(Vec::new()),
                    shown: cells.clone(),
                };
                display.forget();
                let mut pairs = display.shown.content.iter().zip(&cells.content);
                assert!(pairs.all(|(shown, cell)| shown != cell), "{look:?}");
            }
        });
    }

    #[test]
    fn a_terminal_that_changed_its_size_shows_the_new_frame_and_nothing_of_the_old() {
        let mut display = Display::new(TestBackend::new(12, 3));
        for (width, height) in [(12, 3), (20, 5), (9, 2)] {
            display.backend.resize(width, height);
            let mut cells = display.blank().unwrap();
            assert_eq!(cells.area, Rect::new(0, 0, width, height));
            cells.set_string(0, 0, "pitwall", Style::new());
            cells.set_string(0, height - 1, format!("{width}"), Style::new());
            display.show(&cells).unwrap();
            assert_eq!(display.backend.buffer(), &cells);
        }
    }
}
