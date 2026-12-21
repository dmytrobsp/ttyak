//! Video playback with sound: `ffmpeg` (a runtime dependency on PATH) decodes to raw RGB
//! frames and f32 PCM over pipes; frames are drawn with ratatui-image, audio plays via cpal.

use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, sync_channel};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use image::{DynamicImage, RgbImage};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect, Size};
use ratatui::style::Style;
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use ratatui_image::{Image, Resize};
use serde_json::Value;


/// Frames per second we decode at (terminal graphics cannot keep up with more).
const FPS: f64 = 12.0;
/// Widest frame we decode, in pixels.
const MAX_WIDTH: u32 = 960;

#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub width: u32,
    pub height: u32,
    pub duration: Option<f64>,
    pub has_audio: bool,
}

/// Parse `ffprobe -show_streams -show_format -of json`.
pub fn parse_probe(v: &Value) -> Option<Probe> {
    let streams = v["streams"].as_array()?;
    let video = streams.iter().find(|s| s["codec_type"] == "video")?;
    Some(Probe {
        width: video["width"].as_u64()? as u32,
        height: video["height"].as_u64()? as u32,
        duration: v["format"]["duration"].as_str().and_then(|d| d.parse().ok()),
        has_audio: streams.iter().any(|s| s["codec_type"] == "audio"),
    })
}

/// Frame size that fits `max` pixels (and `MAX_WIDTH`) keeping the aspect ratio, never
/// upscaling; even dimensions as most pixel formats require.
pub fn fit_frame(src: (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let (w, h) = (src.0.max(1) as f64, src.1.max(1) as f64);
    let scale = (max.0.min(MAX_WIDTH) as f64 / w).min(max.1 as f64 / h).min(1.0);
    let even = |x: f64| ((x as u32) & !1).max(2);
    (even(w * scale), even(h * scale))
}

/// Index of the frame to show after `played` seconds of playback.
pub fn frame_due(played: f64, fps: f64) -> u64 {
    (played.max(0.0) * fps).floor() as u64
}

enum AudioCmd {
    Play,
    Pause,
}

pub struct Player {
    pub title: String,
    frame_size: (u32, u32),
    frames: Receiver<Vec<u8>>,
    /// Index of the next frame the receiver will hand out.
    next_frame: u64,
    current: Option<DynamicImage>,
    encoded: Option<(Size, Protocol)>,
    started: Instant,
    paused_at: Option<Instant>,
    paused_total: Duration,
    duration: Option<f64>,
    audio: Option<SyncSender<AudioCmd>>,
    has_audio: bool,
    /// Seeked while paused: show the frame at the new place once.
    show_one: bool,
    children: Vec<Child>,
    file: PathBuf,
    pub finished: bool,
    /// Last drawn area, for clicks.
    pub area: Rect,
}

impl Player {
    /// Start decoding `file` (deleted when the player is dropped) for an area of
    /// `max_px` pixels.
    pub fn start(title: String, file: PathBuf, max_px: (u32, u32)) -> anyhow::Result<Player> {
        let player = Self::start_inner(title, file.clone(), max_px);
        if player.is_err() {
            let _ = std::fs::remove_file(&file);
        }
        player
    }

    fn start_inner(title: String, file: PathBuf, max_px: (u32, u32)) -> anyhow::Result<Player> {
        let probe = probe(&file)?;
        let (w, h) = fit_frame((probe.width, probe.height), max_px);
        let mut children = Vec::new();
        let (video, frames) = start_video(&file, (w, h), 0.0)?;
        children.push(video);
        let audio = if probe.has_audio {
            match start_audio(&file, 0.0) {
                Ok((child, ctl)) => {
                    children.push(child);
                    Some(ctl)
                }
                Err(e) => {
                    tracing::warn!("no audio: {e}");
                    None
                }
            }
        } else {
            None
        };
        Ok(Player {
            title,
            frame_size: (w, h),
            frames,
            next_frame: 0,
            current: None,
            encoded: None,
            started: Instant::now(),
            paused_at: None,
            paused_total: Duration::ZERO,
            duration: probe.duration,
            audio,
            has_audio: probe.has_audio,
            show_one: false,
            children,
            file,
            finished: false,
            area: Rect::default(),
        })
    }

    /// Jump `delta` seconds (back when negative), staying inside the video: the decoders start
    /// again at the new place; paused stays paused.
    pub fn seek(&mut self, delta: f64) {
        let to = seek_target(self.played(), delta, self.duration);
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        self.children.clear();
        self.audio = None;
        match start_video(&self.file, self.frame_size, to) {
            Ok((child, frames)) => {
                self.children.push(child);
                self.frames = frames;
            }
            Err(e) => {
                tracing::warn!("seeking the video failed: {e}");
                self.finished = true;
                return;
            }
        }
        if self.has_audio {
            match start_audio(&self.file, to) {
                Ok((child, ctl)) => {
                    self.children.push(child);
                    self.audio = Some(ctl);
                }
                Err(e) => tracing::warn!("no audio after seeking: {e}"),
            }
        }
        let now = Instant::now();
        self.started = now - Duration::from_secs_f64(to);
        self.paused_total = Duration::ZERO;
        if self.paused_at.is_some() {
            self.paused_at = Some(now);
            self.send_audio(AudioCmd::Pause);
            self.show_one = true;
        }
        self.next_frame = frame_due(to, FPS);
        self.finished = false;
    }

    fn played(&self) -> f64 {
        let now = self.paused_at.unwrap_or_else(Instant::now);
        (now - self.started).saturating_sub(self.paused_total).as_secs_f64()
    }

    pub fn paused(&self) -> bool {
        self.paused_at.is_some()
    }

    pub fn toggle_pause(&mut self) {
        match self.paused_at.take() {
            Some(at) => {
                self.paused_total += at.elapsed();
                self.send_audio(AudioCmd::Play);
            }
            None => {
                self.paused_at = Some(Instant::now());
                self.send_audio(AudioCmd::Pause);
            }
        }
    }

    fn send_audio(&self, cmd: AudioCmd) {
        if let Some(a) = &self.audio {
            let _ = a.try_send(cmd);
        }
    }

    /// Take the frame due now (dropping late ones); true if the picture changed.
    pub fn advance(&mut self) -> bool {
        if (self.paused() && !self.show_one) || self.finished {
            return false;
        }
        let due = frame_due(self.played(), FPS);
        let mut changed = false;
        while self.next_frame <= due {
            match self.frames.try_recv() {
                Ok(buf) => {
                    self.next_frame += 1;
                    if self.next_frame > due {
                        if let Some(img) = RgbImage::from_raw(self.frame_size.0, self.frame_size.1, buf) {
                            self.current = Some(DynamicImage::ImageRgb8(img));
                            self.encoded = None;
                            self.show_one = false;
                            changed = true;
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.finished = true;
                    break;
                }
            }
        }
        changed
    }

    pub fn draw(&mut self, f: &mut Frame, area: Rect, picker: &Picker) {
        self.area = area;
        super::media::clear_popup(f, area);
        let clock = |s: f64| format!("{}:{:02}", s as u64 / 60, s as u64 % 60);
        let total = self.duration.map(|d| format!(" / {}", clock(d))).unwrap_or_default();
        let state = if self.finished {
            "ended"
        } else if self.paused() {
            "paused"
        } else {
            "playing"
        };
        let sound = if self.audio.is_some() { "" } else { " · no sound" };
        // Wall time keeps running after the last frame; the clock should not.
        let shown = self.duration.map_or(self.played(), |d| self.played().min(d));
        let title = format!(" {} · {state} {}{total}{sound} ", self.title, clock(shown));
        let block = Block::default().borders(Borders::ALL).border_style(Style::default().fg(super::theme::p().accent)).title(title);
        let inner = block.inner(area);
        f.render_widget(block, area);
        let Some(img) = &self.current else {
            f.render_widget(Paragraph::new("Starting video…").style(Style::default().fg(super::theme::p().dim)), inner);
            return;
        };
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

impl Drop for Player {
    fn drop(&mut self) {
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_file(&self.file);
    }
}

fn probe(file: &Path) -> anyhow::Result<Probe> {
    let out = Command::new("ffprobe").args(probe_args(file)).stdin(Stdio::null()).output()?;
    let v: Value = serde_json::from_slice(&out.stdout)?;
    parse_probe(&v).ok_or_else(|| anyhow::anyhow!("no video stream"))
}

/// Decode the audio track to f32 PCM at the output device's rate and play it on a
/// dedicated thread (cpal streams are not `Send` on every backend).
/// Where a jump of `delta` seconds from `played` lands: not before the start, and (when the
/// length is known) a moment before the end.
pub fn seek_target(played: f64, delta: f64, duration: Option<f64>) -> f64 {
    let to = (played + delta).max(0.0);
    match duration {
        Some(d) => to.min((d - 1.0).max(0.0)),
        None => to,
    }
}

/// ffprobe's and ffmpeg's input may only be a file on this machine: nothing it names is fetched from anywhere.
const LOCAL_ONLY: [&str; 2] = ["-protocol_whitelist", "file"];

/// ffprobe's arguments to describe `file`.
fn probe_args(file: &Path) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["-v", "error", LOCAL_ONLY[0], LOCAL_ONLY[1], "-show_streams", "-show_format", "-of", "json"].map(Into::into).into();
    args.push(file.into());
    args
}

/// ffmpeg's arguments to read `file` from `from` seconds on, then `output`'s.
fn ffmpeg_args(file: &Path, from: f64, output: &[&str]) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["-v", "error", "-nostdin", LOCAL_ONLY[0], LOCAL_ONLY[1], "-ss", &format!("{from:.3}"), "-i"].map(Into::into).into();
    args.push(file.into());
    args.extend(output.iter().map(Into::into));
    args
}

/// ffmpeg's arguments to decode `file` from `from` seconds into RGB frames of `size` at [`FPS`] on its stdout.
fn video_args(file: &Path, (w, h): (u32, u32), from: f64) -> Vec<std::ffi::OsString> {
    ffmpeg_args(file, from, &["-an", "-vf", &format!("fps={FPS},scale={w}:{h}"), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
}

/// ffmpeg's arguments to decode `file`'s sound from `from` seconds into f32 PCM of `channels` at `rate` on its stdout.
fn audio_args(file: &Path, from: f64, channels: u16, rate: u32) -> Vec<std::ffi::OsString> {
    ffmpeg_args(file, from, &["-vn", "-f", "f32le", "-ac", &channels.to_string(), "-ar", &rate.to_string(), "-"])
}

/// Decode `file` from `from` seconds into RGB frames of `size` at [`FPS`].
fn start_video(file: &Path, size: (u32, u32), from: f64) -> anyhow::Result<(Child, Receiver<Vec<u8>>)> {
    let (w, h) = size;
    let mut video = Command::new("ffmpeg")
        .args(video_args(file, size, from))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut out = video.stdout.take().ok_or_else(|| anyhow::anyhow!("no ffmpeg stdout"))?;
    let (tx, frames) = sync_channel::<Vec<u8>>(8);
    let frame_len = (w * h * 3) as usize;
    std::thread::spawn(move || {
        loop {
            let mut buf = vec![0u8; frame_len];
            if out.read_exact(&mut buf).is_err() || tx.send(buf).is_err() {
                break;
            }
        }
    });
    Ok((video, frames))
}

fn start_audio(file: &Path, from: f64) -> anyhow::Result<(Child, SyncSender<AudioCmd>)> {
    let device = cpal::default_host().default_output_device().ok_or_else(|| anyhow::anyhow!("no audio output device"))?;
    let supported = device.default_output_config()?;
    let config = supported.config();
    let (rate, channels) = (config.sample_rate, config.channels);
    let mut child = Command::new("ffmpeg")
        .args(audio_args(file, from, channels, rate))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut out = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no ffmpeg stdout"))?;
    // ~0.25 s chunks; the bound gives backpressure while paused.
    let (pcm_tx, pcm_rx) = sync_channel::<Vec<f32>>(8);
    std::thread::spawn(move || {
        let chunk = (rate as usize * channels as usize / 4) * 4;
        loop {
            let mut bytes = vec![0u8; chunk];
            let n = match out.read(&mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(n) => n - n % 4,
            };
            let samples: Vec<f32> = bytes[..n].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
            if pcm_tx.send(samples).is_err() {
                break;
            }
        }
    });
    let (ctl_tx, ctl_rx) = sync_channel::<AudioCmd>(4);
    std::thread::spawn(move || {
        let mut queue: VecDeque<f32> = VecDeque::new();
        let callback = move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
            while queue.len() < out.len() {
                match pcm_rx.try_recv() {
                    Ok(chunk) => queue.extend(chunk),
                    Err(_) => break,
                }
            }
            for s in out.iter_mut() {
                *s = queue.pop_front().unwrap_or(0.0);
            }
        };
        let stream = match device.build_output_stream::<f32, _, _>(config, callback, |e| tracing::warn!("audio stream error: {e}"), None) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("audio stream failed: {e}");
                return;
            }
        };
        let _ = stream.play();
        // Lives until the player drops its sender.
        while let Ok(cmd) = ctl_rx.recv() {
            let _ = match cmd {
                AudioCmd::Play => stream.play(),
                AudioCmd::Pause => stream.pause(),
            };
        }
    });
    Ok((child, ctl_tx))
}

/// Where videos being played are kept: a folder of ttyak's own in the cache folder, owner-only.
fn video_dir() -> anyhow::Result<PathBuf> {
    Ok(slack_core::session::project_dirs().ok_or_else(|| anyhow::anyhow!("no home directory"))?.cache_dir().join("video"))
}

/// A new file of this run in `dir` (made owner-only; the file owner-only before the first byte), after removing what
/// older runs left there; where it is.
fn new_video_file(dir: &Path, id: &str, ext: &str) -> anyhow::Result<(PathBuf, std::fs::File)> {
    static SAVED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    slack_core::session::create_private_dir(dir)?;
    remove_leftovers(dir);
    let plain = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric());
    // A video container's extension only (ffmpeg goes by it): never a playlist's.
    let container = ["mp4", "m4v", "mov", "webm", "mkv", "avi"].iter().any(|c| c.eq_ignore_ascii_case(ext));
    let (id, ext) = (if plain(id, 32) { id } else { "video" }, if container { ext } else { "mp4" });
    let n = SAVED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = dir.join(format!("{}-{n}-{id}.{ext}", std::process::id()));
    let file = slack_core::session::create_private_new(&path)?;
    Ok((path, file))
}

/// At ttyak's start: removes what runs that are gone left, in the video folder and (older versions) in the temporary
/// folder `temp`, where only the user's own `ttyak-<pid>-…` files are touched.
pub fn remove_stale() {
    if let Ok(dir) = video_dir() {
        remove_stale_in(&dir, &std::env::temp_dir());
    }
}

fn remove_stale_in(video: &Path, temp: &Path) {
    remove_leftovers(video);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        let Ok(entries) = std::fs::read_dir(temp) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(rest) = name.strip_prefix("ttyak-") else { continue };
            let Some((pid, tail)) = rest.split_once('-') else { continue };
            let Ok(pid) = pid.parse::<u32>() else { continue };
            if tail.is_empty() || !entry.metadata().is_ok_and(|m| m.is_file() && m.uid() == me) {
                continue;
            }
            if !process_exists(pid) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    #[cfg(not(unix))]
    let _ = temp;
}

/// Whether a process `pid` exists.
#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    i32::try_from(pid).is_ok_and(|p| p > 0 && (unsafe { libc::kill(p, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)))
}

/// Removes from `dir` the files of runs that are gone (a crash left them): named `<pid>-…`, the pid not this run's and
/// no process (Windows: no way to ask, so a day old).
fn remove_leftovers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.split('-').next().and_then(|p| p.parse::<u32>().ok()) else { continue };
        if pid == std::process::id() || !entry.file_type().is_ok_and(|t| t.is_file()) {
            continue;
        }
        #[cfg(unix)]
        let gone = !process_exists(pid);
        #[cfg(not(unix))]
        let gone = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > std::time::Duration::from_secs(24 * 3600)));
        if gone {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Download a video attachment to a file of ttyak's own, owner-only (removed when the player closes).
pub async fn download(client: slack_core::Client, file: slack_core::types::File) -> anyhow::Result<PathBuf> {
    let url = file.mp4.as_deref().or(file.url_private_download.as_deref()).or(file.url_private.as_deref()).ok_or_else(|| anyhow::anyhow!("no video URL"))?.to_string();
    // Written as it arrives, never held in memory whole.
    let download = client.download_stream(&url).await?;
    let ext = Path::new(&file.name).extension().and_then(|e| e.to_str()).unwrap_or("mp4");
    let (dir, id, ext) = (video_dir()?, file.id.clone(), ext.to_string());
    let (path, out) = tokio::task::spawn_blocking(move || new_video_file(&dir, &id, &ext)).await??;
    let mut out = tokio::fs::File::from_std(out);
    if let Err(e) = super::files::write_out(download, &mut out).await {
        drop(out);
        let _ = tokio::fs::remove_file(&path).await;
        return Err(e);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `bytes` as a new video file in `dir`, as a download writes it.
    fn save_video(dir: &Path, id: &str, ext: &str, bytes: &[u8]) -> anyhow::Result<PathBuf> {
        use std::io::Write;
        let (path, mut file) = new_video_file(dir, id, ext)?;
        file.write_all(bytes)?;
        Ok(path)
    }

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_player_reads_only_its_local_file() {
        let file = Path::new("/cache/video/1-0-F1.mp4");
        for args in [probe_args(file), video_args(file, (10, 8), 1.5), audio_args(file, 1.5, 2, 48000)] {
            let at = |a: &str| args.iter().position(|x| x == a);
            let (allow, input) = (at("-protocol_whitelist").unwrap_or_else(|| panic!("{args:?}")), at(file.to_str().unwrap()).unwrap());
            assert!(allow < input && args[allow + 1] == "file", "{args:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_video_is_kept_as_a_video_container() {
        let dir = Temp(std::env::temp_dir().join(format!("ttyak-video-test-c-{}", std::process::id())));
        for (ext, kept) in [("mp4", "mp4"), ("MOV", "MOV"), ("webm", "webm"), ("mkv", "mkv"), ("m4v", "m4v"), ("m3u8", "mp4"), ("m3u", "mp4"), ("txt", "mp4"), ("concat", "mp4")] {
            let path = save_video(&dir.0, "F0000000001", ext, b"").unwrap();
            assert_eq!(path.extension().and_then(|e| e.to_str()), Some(kept), "{ext}");
        }
    }

    #[cfg(unix)]
    fn mode(p: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_video_is_in_a_private_folder_owner_only() {
        let dir = Temp(std::env::temp_dir().join(format!("ttyak-video-test-a-{}", std::process::id())));
        let folder = dir.0.join("video");
        let path = save_video(&folder, "F0000000001", "mp4", b"bytes").unwrap();
        assert_eq!(path.parent(), Some(folder.as_path()));
        assert_eq!((mode(&folder), mode(&path)), (0o700, 0o600));
        assert_eq!(std::fs::read(&path).unwrap(), b"bytes");
        let again = save_video(&folder, "F0000000001", "mp4", b"more").unwrap();
        assert_ne!(again, path, "the same video opened twice is two files, none replaced");
        assert_eq!(std::fs::read(&path).unwrap(), b"bytes");
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_video_s_name_stays_inside_the_folder() {
        let dir = Temp(std::env::temp_dir().join(format!("ttyak-video-test-b-{}", std::process::id())));
        let path = save_video(&dir.0, "../../x", "mp4/../../y", b"").unwrap();
        assert_eq!(path.parent(), Some(dir.0.as_path()));
        assert_eq!(path.extension().and_then(|e| e.to_str()), Some("mp4"), "an odd extension is not kept");
    }

    #[test]
    fn a_video_that_cannot_be_played_is_removed() {
        let dir = Temp(std::env::temp_dir().join(format!("ttyak-video-test-d-{}", std::process::id())));
        let path = save_video(&dir.0, "F0000000001", "mp4", b"not a video").unwrap();
        assert!(Player::start("t".into(), path.clone(), (100, 100)).is_err());
        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_start_removes_old_files_of_gone_runs_in_both_places() {
        let dir = Temp(std::env::temp_dir().join(format!("ttyak-video-test-e-{}", std::process::id())));
        let (video, temp) = (dir.0.join("video"), dir.0.join("tmp"));
        std::fs::create_dir_all(&video).unwrap();
        std::fs::create_dir_all(&temp).unwrap();
        let gone = |d: &Path, n: &str| d.join(format!("{}-{n}", u32::MAX));
        let (a, b) = (gone(&video, "1-F1.mp4"), gone(&temp, "F2.mp4").with_file_name(format!("ttyak-{}-F2.mp4", u32::MAX)));
        let alive = temp.join("ttyak-1-F3.mp4");
        let cookies = temp.join(format!("ttyak-cookies-{}-9", u32::MAX));
        let other = temp.join(format!("other-{}-F4.mp4", u32::MAX));
        for f in [&a, &b, &alive, &cookies, &other] {
            std::fs::write(f, "x").unwrap();
        }
        remove_stale_in(&video, &temp);
        assert!(!a.exists() && !b.exists(), "a gone run's files");
        assert!(alive.exists() && cookies.exists() && other.exists(), "a live run's, a cookie copy, anything else");
    }

    #[cfg(unix)]
    #[test]
    fn a_start_removes_the_files_of_runs_that_are_gone_only() {
        let dir = Temp(std::env::temp_dir().join(format!("ttyak-video-test-c-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let gone = dir.0.join(format!("{}-1-F1.mp4", u32::MAX));
        let mine = dir.0.join(format!("{}-1-F2.mp4", std::process::id()));
        let alive = dir.0.join("1-1-F3.mp4"); // pid 1 is always there
        let other = dir.0.join("notes.txt");
        for f in [&gone, &mine, &alive, &other] {
            std::fs::write(f, "x").unwrap();
        }
        remove_leftovers(&dir.0);
        assert!(!gone.exists() && mine.exists() && alive.exists() && other.exists());
    }

    #[test]
    fn probe_parsing() {
        let v = serde_json::json!({"streams":[{"codec_type":"video","width":640,"height":360},{"codec_type":"audio"}],"format":{"duration":"6.000000"}});
        assert_eq!(parse_probe(&v), Some(Probe { width: 640, height: 360, duration: Some(6.0), has_audio: true }));
        assert_eq!(parse_probe(&serde_json::json!({"streams":[{"codec_type":"audio"}]})), None);
    }

    #[test]
    fn frame_fitting() {
        assert_eq!(fit_frame((1920, 1080), (1200, 900)), (960, 540));
        assert_eq!(fit_frame((640, 360), (2000, 2000)), (640, 360));
        assert_eq!(fit_frame((641, 361), (320, 1000)), (320, 180));
        assert_eq!(fit_frame((100, 1000), (500, 101)), (10, 100));
    }

    #[test]
    fn seeking_stays_inside() {
        assert_eq!(seek_target(25.0, 10.0, Some(30.0)), 29.0, "a moment before the end");
        assert_eq!(seek_target(4.0, -10.0, Some(30.0)), 0.0, "not before the start");
        assert_eq!(seek_target(12.5, 10.0, Some(60.0)), 22.5);
        assert_eq!(seek_target(12.5, 10.0, None), 22.5, "unknown length: no upper bound");
        assert_eq!(seek_target(0.0, 10.0, Some(0.5)), 0.0, "shorter than the margin");
    }

    #[test]
    fn frames_due() {
        assert_eq!(frame_due(0.0, 12.0), 0);
        assert_eq!(frame_due(1.0, 12.0), 12);
        assert_eq!(frame_due(-1.0, 12.0), 0);
    }
}
