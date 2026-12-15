//! Full view of a text snippet (`o` on a message with one): the whole file, scrollable.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use slack_core::types::File;


pub struct SnippetView {
    pub file: File,
    /// The downloaded text, or why it could not be loaded.
    pub text: Option<Result<String, String>>,
    /// The text's lines, highlighted.
    lines: Vec<Vec<Span<'static>>>,
    /// The line drawn on the top row at the last draw.
    pub scroll: usize,
    /// Its view (the keys and the wheel push intents there).
    pub view: super::listview::LineView,
    /// Rows of text on the last draw (for paging).
    pub height: usize,
    /// Last drawn area, for clicks.
    pub area: Rect,
}

impl SnippetView {
    pub fn new(file: File) -> SnippetView {
        SnippetView { file, text: None, lines: vec![], scroll: 0, view: Default::default(), height: 0, area: Rect::default() }
    }

    pub fn set_text(&mut self, result: Result<String, String>) {
        if let Ok(t) = &result {
            self.lines = super::highlight::highlight(t, &[&self.file.title, &self.file.name], &self.file.filetype, Style::default().fg(super::theme::p().code_fg));
        }
        self.text = Some(result);
    }


    pub fn draw(&mut self, f: &mut Frame, area: Rect) {
        self.area = area;
        super::media::clear_popup(f, area);
        let name = if self.file.title.is_empty() { &self.file.name } else { &self.file.title };
        let lang = super::highlight::language(&self.file).unwrap_or(&self.file.pretty_type);
        let lang = if lang.is_empty() { String::new() } else { format!(" · {lang}") };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(super::theme::p().accent))
            .title(format!(" {name}{lang} "));
        let inner = block.inner(area);
        self.height = inner.height as usize;
        self.scroll = self.view.top(self.lines.len(), inner.width as usize, self.height);
        let lines: Vec<Line> = match &self.text {
            None => vec![Line::styled("Loading…", Style::default().fg(super::theme::p().dim))],
            Some(Err(e)) => vec![Line::styled(format!("cannot load the snippet: {e}"), Style::default().fg(super::theme::p().danger))],
            Some(Ok(_)) => {
                let digits = self.lines.len().max(1).to_string().len();
                let room = (inner.width as usize).saturating_sub(digits + 3);
                self.lines
                    .iter()
                    .enumerate()
                    .skip(self.scroll)
                    .take(self.height)
                    .map(|(n, spans)| {
                        let mut line = vec![Span::styled(format!("{:>digits$} │ ", n + 1), Style::default().fg(super::theme::p().dim))];
                        line.extend(super::highlight::clip_spans(spans.clone(), room));
                        Line::from(line)
                    })
                    .collect()
            }
        };
        f.render_widget(Paragraph::new(lines).block(block), area);
        if matches!(self.text, Some(Ok(_))) {
            super::scroll::indicator(f, area, self.scroll, self.height, self.lines.len(), Style::default().fg(super::theme::p().accent));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_stops_at_the_end() {
        use crate::tui::viewport::Intent;
        let mut v = SnippetView::new(File::default());
        v.set_text(Ok((1..=30).map(|n| n.to_string()).collect::<Vec<_>>().join("\n")));
        // Ten rows of text inside the frame.
        let draw = |v: &mut SnippetView| {
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 12)).unwrap().draw(|f| v.draw(f, f.area())).unwrap();
            v.scroll
        };
        draw(&mut v);
        v.view.push(Intent::Lines(100));
        assert_eq!(draw(&mut v), 20);
        v.view.push(Intent::Lines(-3));
        assert_eq!(draw(&mut v), 17);
        v.view.push(Intent::Lines(-100));
        assert_eq!(draw(&mut v), 0);
    }
}
