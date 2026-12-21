//! Full-window image viewer for the images of one message.

use image::DynamicImage;
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect, Size};
use ratatui::style::Style;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use ratatui_image::{Image, Resize};
use slack_core::types::File;

use super::text;

pub enum Loaded {
    Loading,
    Ready(DynamicImage),
    Failed(String),
}

pub struct Viewer {
    pub files: Vec<File>,
    pub index: usize,
    pub image: Loaded,
    /// The image encoded for the last inner area it was drawn in.
    encoded: Option<(Size, Protocol)>,
    /// Last drawn area, for clicks.
    pub area: Rect,
}

impl Viewer {
    pub fn new(files: Vec<File>, index: usize) -> Viewer {
        Viewer { files, index, image: Loaded::Loading, encoded: None, area: Rect::default() }
    }

    pub fn file(&self) -> &File {
        &self.files[self.index]
    }

    /// Show the image at `index + delta` (wrapping); returns true if it changed.
    pub fn step(&mut self, delta: isize) -> bool {
        let n = self.files.len() as isize;
        let next = (self.index as isize + delta).rem_euclid(n.max(1)) as usize;
        if next == self.index {
            return false;
        }
        self.index = next;
        self.image = Loaded::Loading;
        self.encoded = None;
        true
    }

    pub fn set_image(&mut self, file_id: &str, image: Result<DynamicImage, String>) {
        if self.file().id == file_id {
            self.image = match image {
                Ok(img) => Loaded::Ready(img),
                Err(e) => Loaded::Failed(e),
            };
            self.encoded = None;
        }
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, picker: &Picker) {
        self.area = area;
        super::media::clear_popup(f, area);
        let file = self.file().clone();
        let name = if file.title.is_empty() { file.name.clone() } else { file.title.clone() };
        let count = if self.files.len() > 1 { format!(" · {}/{}", self.index + 1, self.files.len()) } else { String::new() };
        let title = format!(" {name} · {}{count} ", text::human_size(file.size));
        let block = Block::default().borders(Borders::ALL).border_style(Style::default().fg(super::theme::p().accent)).title(title);
        let inner = block.inner(area);
        f.render_widget(block, area);
        match &self.image {
            Loaded::Loading => f.render_widget(Paragraph::new("Loading image…").style(Style::default().fg(super::theme::p().dim)), inner),
            Loaded::Failed(e) => f.render_widget(Paragraph::new(format!("Could not load the image: {e}")).style(Style::default().fg(super::theme::p().dim)), inner),
            Loaded::Ready(img) => {
                let size = Size::new(inner.width, inner.height);
                if self.encoded.as_ref().is_none_or(|(s, _)| *s != size) {
                    self.encoded = picker.new_protocol(img.clone(), size, Resize::Fit(None)).ok().map(|p| (size, p));
                }
                if let Some((_, proto)) = &self.encoded {
                    let fit = proto.size();
                    let [x] = Layout::horizontal([Constraint::Length(fit.width)]).flex(Flex::Center).areas(inner);
                    let [cell] = Layout::vertical([Constraint::Length(fit.height)]).flex(Flex::Center).areas(x);
                    f.render_widget(Image::new(proto), cell);
                }
            }
        }
    }
}

/// The address of the version of `file` the viewer shows: the 1024-pixel thumbnail, else the picture itself when the
/// viewer can read it (a known size up to [`slack_core::api::PICTURE_MAX_BYTES`]), else the largest other thumbnail,
/// else the picture itself (which then says it is too large).
fn full_url(file: &File) -> Option<&str> {
    let readable = (1..=slack_core::api::PICTURE_MAX_BYTES as u64).contains(&file.size);
    let original = file.url_private.as_deref();
    file.thumb_1024.as_deref().or(original.filter(|_| readable)).or(file.preview_url(2048)).or(original)
}

/// Download and decode the large version of an image file.
pub async fn load_full(client: slack_core::Client, file: File) -> anyhow::Result<DynamicImage> {
    let url = full_url(&file).ok_or_else(|| anyhow::anyhow!("no image URL"))?.to_string();
    let bytes = client.download(&url, slack_core::api::PICTURE_MAX_BYTES).await?;
    tokio::task::spawn_blocking(move || super::media::decode(&bytes, super::media::VIEWER_DECODE)).await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_shows_the_largest_version_it_can_read() {
        let mb = 1024 * 1024;
        let picture = |size: u64, t1024: bool, t720: bool| File { mimetype: "image/jpeg".into(), size, url_private: Some("https://files.slack.com/files-pri/T0-F0/p.jpg".into()), thumb_1024: t1024.then(|| "https://files.slack.com/files-tmb/T0-F0-a/p_1024.jpg".into()), thumb_720: t720.then(|| "https://files.slack.com/files-tmb/T0-F0-a/p_720.jpg".into()), ..Default::default() };
        assert_eq!(full_url(&picture(90 * mb, true, true)), Some("https://files.slack.com/files-tmb/T0-F0-a/p_1024.jpg"));
        assert_eq!(full_url(&picture(2 * mb, false, true)), Some("https://files.slack.com/files-pri/T0-F0/p.jpg"));
        // Too large for the viewer to read: the largest thumbnail instead.
        assert_eq!(full_url(&picture(90 * mb, false, true)), Some("https://files.slack.com/files-tmb/T0-F0-a/p_720.jpg"));
        assert_eq!(full_url(&picture(0, false, true)), Some("https://files.slack.com/files-tmb/T0-F0-a/p_720.jpg"), "a size not known");
        assert_eq!(full_url(&picture(90 * mb, false, false)), Some("https://files.slack.com/files-pri/T0-F0/p.jpg"), "nothing else: tried, and said too large");
    }

    #[test]
    fn stepping_wraps_and_resets() {
        let files: Vec<File> = (0..3).map(|i| File { id: format!("F{i}"), ..Default::default() }).collect();
        let mut v = Viewer::new(files, 0);
        v.set_image("F0", Err("x".into()));
        assert!(v.step(-1));
        assert_eq!(v.index, 2);
        assert!(matches!(v.image, Loaded::Loading));
        // A late result for another file is ignored.
        v.set_image("F0", Err("late".into()));
        assert!(matches!(v.image, Loaded::Loading));
        let mut single = Viewer::new(vec![File::default()], 0);
        assert!(!single.step(1));
    }
}
