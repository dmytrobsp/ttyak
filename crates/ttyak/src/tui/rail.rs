//! The workspace rail (with two or more workspaces): a tile per workspace left of the
//! sidebar — its initials in its own colour, the shown one marked (a full accent bar `▌`; a thin dim one `▎`
//! beside another with unread messages), in its bottom-right corner what needs you there (two cells: ` 3`, `9+`) —
//! and a click on one switches, as Alt+1…9 do.

use std::collections::{HashMap, HashSet};

use ratatui::Frame;
use ratatui::buffer::CellDiffOption;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use ratatui_image::sliced::{SignedPosition, SlicedImage};
use slack_core::types::File;

use super::media::{Media, Thumb};
use super::others::Badge;

/// Columns taken: a marker, a four-cell tile, a space.
pub const WIDTH: u16 = 6;

/// Draw the rail in `area`: a workspace's logo over its tile where it has one and the
/// terminal draws pictures, else its initials; a signed-out one (`signed_out`) dim, with `⊘` in the corner
/// where a count would go. Returns each workspace's tile (for clicks) and the logos to load.
#[allow(clippy::too_many_arguments)]
pub fn draw(f: &mut Frame, area: Rect, labels: &[String], shown: usize, badges: &HashMap<usize, Badge>, logos: &HashMap<usize, File>, media: &Media, signed_out: &HashSet<usize>) -> (Vec<Rect>, Vec<(File, (u16, u16))>) {
    let p = super::theme::p();
    let mut tiles = Vec::new();
    let mut wanted = Vec::new();
    for (i, label) in labels.iter().enumerate() {
        // Three rows each: the tile (two) and a gap.
        let y = area.y + 1 + i as u16 * 3;
        if y + 2 > area.bottom() {
            break;
        }
        // Two accounts in one workspace: the same initials, their own colours.
        let team = label.split(" · ").next().unwrap_or(label);
        let out = signed_out.contains(&i);
        let tile = if out { Style::default().fg(p.dim) } else { Style::default().bg(super::text::user_color(label)).fg(Color::Black).add_modifier(Modifier::BOLD) };
        let other = badges.get(&i).filter(|_| i != shown && !out);
        // The shown one: the full bar; another with unread messages: the same, thinner and dimmer (as others' messages in the gutter).
        let marker = if i == shown { Span::styled("▌", Style::default().fg(p.accent)) } else if other.is_some_and(|b| b.unread || b.attention > 0) { Span::styled("▎", Style::default().fg(p.accent).add_modifier(Modifier::DIM)) } else { Span::raw(" ") };
        // The count over the tile's bottom-right corner, always two cells (the signed-out mark: the last one).
        let corner = match other {
            _ if out => Some(("⊘".to_string(), Style::default().fg(p.dim))),
            Some(Badge { attention: n, .. }) if *n > 0 => Some((if *n > 9 { "9+".to_string() } else { format!(" {n}") }, Style::default().fg(p.badge_fg).bg(p.badge_bg).add_modifier(Modifier::BOLD))),
            _ => None,
        };
        // Alt+digit reaches only 1…9: a tile numbered 10 or more shows no number under a badge (not a cut one).
        let number = if i >= 9 && matches!(corner, Some((ref t, _)) if t != "⊘") { String::new() } else { (i + 1).to_string() };
        let lines = vec![
            Line::from(vec![marker.clone(), Span::styled(format!(" {} ", super::messages::initials(team)), tile)]),
            Line::from(vec![marker, Span::styled(format!(" {number:<3}"), tile.remove_modifier(Modifier::BOLD))]),
        ];
        let rows = Rect { x: area.x, y, width: area.width, height: 2 };
        f.render_widget(Paragraph::new(lines), rows);
        let tile = Rect { x: area.x + 1, y, width: 4, height: 2 };
        // The initials stand in while the logo loads.
        let mut picture = false;
        if let Some(logo) = logos.get(&i).filter(|_| media.graphics() && !out) {
            match media.thumbs.get(&logo.id) {
                Some(Thumb::Ready(proto)) => {
                    f.render_widget(SlicedImage::new(proto, SignedPosition { x: 0, y: 0 }), tile);
                    picture = true;
                }
                Some(_) => {}
                None => wanted.push((logo.clone(), super::media::AVATAR_SIZE_LARGE)),
            }
        }
        // After the picture, so the corner shows the badge (kitty's placeholder there is overwritten).
        if let Some((text, style)) = corner {
            let w = text.chars().count() as u16;
            let buf = f.buffer_mut();
            for (k, ch) in text.chars().enumerate() {
                let cell = &mut buf[(tile.right() - w + k as u16, tile.bottom() - 1)];
                cell.set_symbol(ch.encode_utf8(&mut [0; 4])).set_style(style);
                // Sixel and iTerm2 send the picture once, at its first cell, and wipe the cells under it (the
                // skip they were given is undone): the badge must be written again whenever the picture is sent.
                cell.set_diff_option(if picture { CellDiffOption::AlwaysUpdate } else { CellDiffOption::default() });
            }
        }
        tiles.push(tile);
    }
    (tiles, wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(buf: &ratatui::buffer::Buffer, y: u16) -> String {
        (0..WIDTH).map(|x| buf[(x, y)].symbol().to_string()).collect()
    }

    /// A logo's picture for `picker`, as the picture loader makes it.
    fn picture(picker: &ratatui_image::picker::Picker) -> ratatui_image::sliced::SlicedProtocol {
        let font = picker.font_size();
        let img = image::DynamicImage::new_rgb8(4 * font.width as u32, 2 * font.height as u32);
        ratatui_image::sliced::SlicedProtocol::new(picker, img, Some(ratatui::layout::Size::new(4, 2))).unwrap()
    }

    #[test]
    fn tiles_marks_and_badges() {
        let labels: Vec<String> = ["Test Bed · ann", "Acme Corp", "Test Bed · bob"].map(String::from).into();
        let badges = HashMap::from([(1, Badge { attention: 7, unread: true }), (2, Badge { attention: 0, unread: true }), (0, Badge { attention: 3, unread: true })]);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDTH, 12)).unwrap();
        let mut tiles = vec![];
        let mut wanted = vec![];
        // A logo for the second workspace: wanted with real graphics only.
        let logos = HashMap::from([(1, File { id: "avatar:team:T2".into(), ..Default::default() })]);
        let halfblocks = Media::with(ratatui_image::picker::Picker::halfblocks());
        terminal.draw(|f| (tiles, wanted) = draw(f, f.area(), &labels, 0, &badges, &logos, &halfblocks, &HashSet::new())).unwrap();
        assert!(wanted.is_empty(), "no pictures: the initials");
        let buf = terminal.backend().buffer();
        assert_eq!([row(buf, 1), row(buf, 2), row(buf, 3)], ["▌ TB  ", "▌ 1   ", "      "], "the shown one marked, no badge for it");
        assert_eq!([row(buf, 4), row(buf, 5), row(buf, 6)], ["▎ AC  ", "▎ 2 7 ", "      "], "unread with a mention: the thin bar and the count in the corner, nothing under the tile");
        assert_eq!([row(buf, 7), row(buf, 8), row(buf, 9)], ["▎ TB  ", "▎ 3   ", "      "], "two accounts in one workspace: the same initials; unread only: the thin bar, no count");
        let accent = super::super::theme::p().accent;
        for y in [4, 5, 7, 8] {
            assert_eq!((buf[(0, y)].fg, buf[(0, y)].modifier.contains(Modifier::DIM)), (accent, true), "the accent colour, dimmed");
        }
        assert!(!buf[(0, 1)].modifier.contains(Modifier::DIM), "the shown one's bar is full");
        assert!(!(0..WIDTH).any(|x| buf[(x, 9)].symbol() == "•"), "no dot");
        assert_ne!(buf[(1, 7)].bg, buf[(1, 1)].bg, "but their own colours");
        assert_eq!(tiles, [Rect::new(1, 1, 4, 2), Rect::new(1, 4, 4, 2), Rect::new(1, 7, 4, 2)]);
        // No room for the third.
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDTH, 7)).unwrap();
        terminal.draw(|f| tiles = draw(f, f.area(), &labels, 0, &badges, &HashMap::new(), &halfblocks, &HashSet::new()).0).unwrap();
        assert_eq!(tiles.len(), 2);
        let mut kitty = Media::with(ratatui_image::picker::Picker::halfblocks());
        kitty.picker.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
        terminal.draw(|f| wanted = draw(f, f.area(), &labels, 0, &badges, &logos, &kitty, &HashSet::new()).1).unwrap();
        assert_eq!(wanted.iter().map(|(f, size)| (f.id.as_str(), *size)).collect::<Vec<_>>(), [("avatar:team:T2", (4, 2))], "pictures: its logo, over the tile");
    }

    #[test]
    fn the_count_sits_in_the_tiles_corner_on_two_cells() {
        let labels: Vec<String> = ["Test Bed", "Acme Corp", "Widgets", "Gadgets", "Gizmos"].map(String::from).into();
        let badges = HashMap::from([(1, Badge { attention: 3, unread: true }), (2, Badge { attention: 7, unread: true }), (3, Badge { attention: 10, unread: true }), (4, Badge { attention: 15, unread: true }), (0, Badge { attention: 5, unread: true })]);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDTH, 16)).unwrap();
        terminal.draw(|f| { draw(f, f.area(), &labels, 0, &badges, &HashMap::new(), &Media::with(ratatui_image::picker::Picker::halfblocks()), &HashSet::new()); }).unwrap();
        let buf = terminal.backend().buffer();
        let p = super::super::theme::p();
        // The tile's bottom row: y = 2, 5, 8, 11, 14; the corner is its last two cells.
        let corner = |y: u16| format!("{}{}", buf[(3, y)].symbol(), buf[(4, y)].symbol());
        assert_eq!([corner(2), corner(5), corner(8), corner(11), corner(14)], ["  ", " 3", " 7", "9+", "9+"].map(String::from), "the shown one has none; one digit padded; more than nine: 9+");
        for y in [5, 8, 11, 14] {
            for x in [3, 4] {
                let c = &buf[(x, y)];
                assert_eq!((c.fg, c.bg, c.modifier.contains(Modifier::BOLD)), (p.badge_fg, p.badge_bg, true), "both cells in the badge colours, bold ({x},{y})");
            }
            assert_eq!(buf[(5, y)].symbol(), " ", "nothing past the tile");
            assert_eq!(row(buf, y + 1), "      ", "the row under the tile is empty");
        }
        assert_eq!(buf[(2, 5)].symbol(), "2", "the tile's number is left of it");
        // No mentions: no badge.
        let badges = HashMap::from([(1, Badge { attention: 0, unread: true })]);
        terminal.draw(|f| { draw(f, f.area(), &labels, 0, &badges, &HashMap::new(), &Media::with(ratatui_image::picker::Picker::halfblocks()), &HashSet::new()); }).unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!((buf[(3, 5)].bg, buf[(4, 5)].bg), (buf[(1, 5)].bg, buf[(1, 5)].bg), "zero: nothing in the corner");
        assert_eq!(row(buf, 6), "      ");
    }

    #[test]
    fn a_signed_out_workspace_is_dim_with_a_mark() {
        let labels: Vec<String> = ["Test Bed", "Acme Corp", "Widgets"].map(String::from).into();
        let badges = HashMap::from([(1, Badge { attention: 12, unread: true })]);
        let logos = HashMap::from([(1, File { id: "avatar:team:T2".into(), ..Default::default() })]);
        let mut kitty = Media::with(ratatui_image::picker::Picker::halfblocks());
        kitty.picker.set_protocol_type(ratatui_image::picker::ProtocolType::Kitty);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDTH, 12)).unwrap();
        let mut tiles = vec![];
        let mut wanted = vec![];
        terminal.draw(|f| (tiles, wanted) = draw(f, f.area(), &labels, 0, &badges, &logos, &kitty, &HashSet::from([1]))).unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!([row(buf, 4), row(buf, 5), row(buf, 6)], ["  AC  ", "  2 ⊘ ", "      "], "the mark in the corner, no count, nothing under the tile, the rail as wide");
        let dim = super::super::theme::p().dim;
        for x in 1..5 {
            assert_eq!((buf[(x, 4)].fg, buf[(x, 4)].bg), (dim, Color::Reset), "a dim tile, not its colour");
        }
        assert_eq!((buf[(4, 5)].fg, buf[(4, 5)].bg), (dim, Color::Reset), "the mark is dim, with no badge colour");
        assert_ne!(buf[(1, 7)].bg, Color::Reset, "the others keep their colours");
        assert!(wanted.is_empty(), "no logo fetched for it");
        assert_eq!(tiles.len(), 3, "it can still be clicked (to be told why not)");
    }

    #[test]
    fn the_badge_stays_over_a_logo() {
        use ratatui_image::picker::{Picker, ProtocolType};
        let labels: Vec<String> = ["Test Bed", "Acme Corp"].map(String::from).into();
        let badges = HashMap::from([(1, Badge { attention: 3, unread: true })]);
        let logos = HashMap::from([(1, File { id: "avatar:team:T2".into(), ..Default::default() })]);
        let corner = |buf: &ratatui::buffer::Buffer| [buf[(3, 5)].clone(), buf[(4, 5)].clone()];
        // Half blocks and kitty: the picture is cells (kitty: a placeholder in each); the badge is written after it.
        for kind in [ProtocolType::Halfblocks, ProtocolType::Kitty] {
            let mut picker = Picker::halfblocks();
            picker.set_protocol_type(kind);
            let mut media = Media::with(picker.clone());
            media.thumbs.insert("avatar:team:T2".into(), Thumb::Ready(picture(&picker)));
            // Real graphics are what the rail draws pictures for.
            media.picker.set_protocol_type(ProtocolType::Kitty);
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDTH, 8)).unwrap();
            terminal.draw(|f| { draw(f, f.area(), &labels, 0, &badges, &logos, &media, &HashSet::new()); }).unwrap();
            let buf = terminal.backend().buffer();
            let p = super::super::theme::p();
            let c = corner(buf);
            assert_eq!(format!("{}{}", c[0].symbol(), c[1].symbol()), " 3", "{kind:?}: the badge after the picture");
            assert!(c.iter().all(|c| c.bg == p.badge_bg && c.fg == p.badge_fg && c.diff_option == ratatui::buffer::CellDiffOption::AlwaysUpdate), "{kind:?}");
            let (left, black) = (&buf[(1, 5)], Color::Rgb(0, 0, 0));
            assert!(left.symbol().contains('\u{10EEEE}') || left.bg == black, "{kind:?}: the picture is drawn left of it");
        }
        // Sixel and iTerm2 send the picture at its first cell and wipe the cells under it: the diff from the frame
        // before must contain the badge's cells whenever the picture is on screen, so it is written after it.
        for kind in [ProtocolType::Sixel, ProtocolType::Iterm2] {
            let mut picker = Picker::halfblocks();
            picker.set_protocol_type(kind);
            let mut media = Media::with(picker.clone());
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDTH, 8)).unwrap();
            let mut frame = |media: &Media| {
                let before = terminal.backend().buffer().clone();
                terminal.draw(|f| { draw(f, f.area(), &labels, 0, &badges, &logos, media, &HashSet::new()); }).unwrap();
                let after = terminal.backend().buffer().clone();
                let drawn: Vec<(u16, u16)> = before.diff(&after).iter().map(|(x, y, _)| (*x, *y)).collect();
                (after, drawn)
            };
            let (initials, _) = frame(&media);
            assert_eq!(format!("{}{}", initials[(3, 5)].symbol(), initials[(4, 5)].symbol()), " 3", "{kind:?}: over the initials");
            assert_eq!(initials[(3, 5)].diff_option, ratatui::buffer::CellDiffOption::default());
            media.thumbs.insert("avatar:team:T2".into(), Thumb::Ready(picture(&picker)));
            let (sent, drawn) = frame(&media);
            assert_eq!(format!("{}{}", sent[(3, 5)].symbol(), sent[(4, 5)].symbol()), " 3", "{kind:?}: the badge after the picture");
            assert!(drawn.contains(&(1, 4)), "{kind:?}: the picture is sent");
            assert!(drawn.contains(&(3, 5)) && drawn.contains(&(4, 5)), "{kind:?}: and the badge with it: {drawn:?}");
            assert!(drawn.iter().position(|&c| c == (1, 4)) < drawn.iter().position(|&c| c == (3, 5)), "{kind:?}: after it");
            assert_eq!(sent[(3, 5)].diff_option, ratatui::buffer::CellDiffOption::AlwaysUpdate, "{kind:?}");
            // The picture changes: sent again, the badge with it.
            let img = image::DynamicImage::ImageRgb8(image::ImageBuffer::from_pixel(4 * picker.font_size().width as u32, 2 * picker.font_size().height as u32, image::Rgb([200, 30, 30])));
            let proto = ratatui_image::sliced::SlicedProtocol::new(&picker, img, Some(ratatui::layout::Size::new(4, 2))).unwrap();
            media.thumbs.insert("avatar:team:T2".into(), Thumb::Ready(proto));
            let (_, drawn) = frame(&media);
            assert!(drawn.contains(&(1, 4)) && drawn.contains(&(3, 5)) && drawn.contains(&(4, 5)), "{kind:?}: a new picture: {drawn:?}");
        }
    }

    #[test]
    fn a_tile_numbered_ten_or_more_shows_no_number_under_a_badge() {
        let labels: Vec<String> = (1..=10).map(|n| format!("Space {n}")).collect();
        let badges = HashMap::from([(9, Badge { attention: 2, unread: true }), (8, Badge { attention: 2, unread: true })]);
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(WIDTH, 31)).unwrap();
        terminal.draw(|f| { draw(f, f.area(), &labels, 0, &badges, &HashMap::new(), &Media::with(ratatui_image::picker::Picker::halfblocks()), &HashSet::new()); }).unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!(row(buf, 2 + 8 * 3), "▎ 9 2 ", "nine: its number, then the badge");
        assert_eq!(row(buf, 2 + 9 * 3), "▎   2 ", "ten: no number (not a cut one), the badge");
        assert_eq!(row(buf, 1 + 9 * 3), "▎ S1  ".replace("S1", "S1"), "its initials stay");
    }
}
