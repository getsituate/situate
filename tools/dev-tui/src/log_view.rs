use ratatui::{
    Frame,
    layout::Rect,
    text::Line,
    widgets::{Paragraph, Wrap},
};

const WRAP: Wrap = Wrap { trim: false };

#[derive(Clone, Copy, Default)]
pub struct LogView {
    // Keep the source line so evicting old output does not move the paused view.
    line: usize,
    row: usize,
    delta: isize,
}

impl LogView {
    pub fn scroll_by(&mut self, rows: isize) {
        self.delta = self.delta.saturating_add(rows);
    }

    pub fn discard(&mut self, lines: usize) {
        if lines > self.line {
            self.row = 0;
        }
        self.line = self.line.saturating_sub(lines);
    }

    pub fn render<'a>(
        mut self,
        frame: &mut Frame,
        area: Rect,
        follow: bool,
        count: usize,
        line_at: impl Fn(usize) -> Line<'a>,
    ) -> Self {
        if area.is_empty() || count == 0 {
            return self;
        }
        let height = usize::from(area.height);
        let rows_at = |index| {
            Paragraph::new(line_at(index))
                .wrap(WRAP)
                .line_count(area.width)
        };
        let tail = |view: &mut Self| {
            (view.line, view.row) = (count, 0);
            view.rewind(height, &rows_at);
        };
        if follow {
            tail(&mut self);
        } else {
            self.line = self.line.min(count - 1);
            self.row = self.row.min(rows_at(self.line) - 1);
            if self.delta < 0 {
                self.rewind(self.delta.unsigned_abs(), &rows_at);
            } else {
                self.advance(self.delta as usize, count, &rows_at);
            }
            let mut end = self;
            if end.advance(height, count, &rows_at) > 0 {
                tail(&mut self);
            }
        }
        self.delta = 0;
        let lines: Vec<_> = (self.line..count).take(height).map(line_at).collect();
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(WRAP)
                .scroll((self.row as u16, 0)),
            area,
        );
        self
    }

    fn rewind(&mut self, mut rows: usize, rows_at: &impl Fn(usize) -> usize) {
        while rows > self.row && self.line > 0 {
            rows -= self.row;
            self.line -= 1;
            self.row = rows_at(self.line);
        }
        self.row = self.row.saturating_sub(rows);
    }

    fn advance(
        &mut self,
        mut rows: usize,
        count: usize,
        rows_at: &impl Fn(usize) -> usize,
    ) -> usize {
        while rows > 0 && self.line < count {
            let remaining = rows_at(self.line) - self.row;
            if rows < remaining {
                self.row += rows;
                return 0;
            }
            rows -= remaining;
            self.line += 1;
            self.row = 0;
        }
        rows
    }
}
