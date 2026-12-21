//! Saving attachments and uploading local files.

use std::path::{Path, PathBuf};

use slack_core::types::File;

/// Where saved files go first: `$TTYAK_DOWNLOAD_DIR`, else `setting` (F6, `~` is home) when
/// set, else the user's downloads folder, else a `ttyak` folder (never home itself).
pub fn download_dir(setting: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("TTYAK_DOWNLOAD_DIR") {
        return PathBuf::from(dir);
    }
    if !setting.trim().is_empty() {
        return super::save::expand_home(setting.trim());
    }
    let dirs = directories::UserDirs::new();
    default_download_dir(dirs.as_ref().and_then(|d| d.download_dir().map(Path::to_path_buf)), dirs.as_ref().map(|d| d.home_dir().to_path_buf()))
}

/// The folder for saved files when none is configured: the downloads folder, or `<home>/ttyak` when the system has
/// none (servers, containers) or names home itself, so that a saved name never lands among the home folder's startup
/// files; `<temp>/ttyak` without a home.
pub fn default_download_dir(downloads: Option<PathBuf>, home: Option<PathBuf>) -> PathBuf {
    match (downloads, home) {
        (Some(d), h) if Some(&d) != h.as_ref() => d,
        (_, Some(h)) => h.join("ttyak"),
        _ => std::env::temp_dir().join("ttyak"),
    }
}

/// A name from a message made safe as a file name: its last path component (either kind of separator), no control
/// or format characters (bidi, zero-width) or `:*?"<>|`, no leading dot (hidden and startup files), no trailing dot or space, no Windows device
/// name (`CON`, `NUL`, `COM1`, `CONIN$`, … with or without an extension), at most 240 bytes (the extension kept).
pub fn sanitize_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let plain: String = last.chars().map(|c| if super::super::update::hidden(c) || ":*?\"<>|".contains(c) { '_' } else { c }).collect();
    let plain = plain.trim_end_matches(['.', ' ']);
    let rest = plain.trim_start_matches('.');
    let mut out = if rest.len() < plain.len() { format!("_{rest}") } else { rest.to_string() };
    if out.is_empty() {
        return "file".into();
    }
    let stem = out.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |prefix: &str| stem.strip_prefix(prefix).is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}"));
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT") {
        out.insert(0, '_');
    }
    // Room for " (n)" in a 255-byte name: the stem is cut, the extension (a short one) kept.
    if out.len() > MAX_NAME {
        let (stem, ext) = match out.rfind('.') {
            Some(i) if i > 0 && out.len() - i <= 20 => out.split_at(i),
            _ => (out.as_str(), ""),
        };
        let mut end = MAX_NAME - ext.len();
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        out = format!("{}{ext}", &stem[..end]);
    }
    out
}

/// The longest saved name (bytes), below the file systems' 255 to leave room for " (n)".
const MAX_NAME: usize = 240;

/// Creates `dir/name` (sanitised), or `dir/stem (n).ext` for the first n that does not exist yet, and opens it for
/// writing. The file is made with `create_new`: an entry already there, a link included, is never followed or
/// overwritten, and two saves at once never get the same file.
pub fn create_unique(dir: &Path, name: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    let name = sanitize_name(name);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    for n in 0..10_000u32 {
        let path = if n == 0 { dir.join(&name) } else { dir.join(format!("{stem} ({n}){ext}")) };
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, format!("too many files named like {name}")))
}

/// Whether `path` (links resolved) lies inside one of `roots` (ttyak's own folders).
pub fn is_inside(path: &Path, roots: &[PathBuf]) -> bool {
    let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let path = real(path);
    roots.iter().any(|r| path.starts_with(real(r)))
}

/// Makes `dir` for saving. [`default_download_dir`]'s own `ttyak` folders (`fallbacks`) are made owner-only and must be
/// the user's own; a folder the user chose is made as it is.
pub fn make_dir(dir: &Path, fallbacks: &[PathBuf]) -> std::io::Result<()> {
    if !fallbacks.iter().any(|f| f == dir) {
        return std::fs::create_dir_all(dir);
    }
    slack_core::session::create_private_dir(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions and cannot fail.
        if std::fs::metadata(dir)?.uid() != unsafe { libc::geteuid() } {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "the folder belongs to someone else: choose a folder in F6"));
        }
    }
    Ok(())
}

/// Download one attachment into `dir`; returns where it was written.
pub async fn save(client: slack_core::Client, file: File, dir: PathBuf) -> anyhow::Result<PathBuf> {
    let url = file.url_private_download.as_deref().or(file.url_private.as_deref()).ok_or_else(|| anyhow::anyhow!("{} has no download URL", file.name))?;
    // Written as it arrives, never held in memory whole: a file may be as large as Slack allows.
    let download = client.download_stream(url).await?;
    let fallbacks: Vec<PathBuf> = directories::UserDirs::new().map(|d| d.home_dir().join("ttyak")).into_iter().chain([std::env::temp_dir().join("ttyak")]).collect();
    make_dir(&dir, &fallbacks)?;
    let (path, f) = create_unique(&dir, &file.name)?;
    let mut out = tokio::fs::File::from_std(f);
    if let Err(e) = write_out(download, &mut out).await {
        drop(out);
        let _ = tokio::fs::remove_file(&path).await;
        return Err(e);
    }
    Ok(path)
}

/// Write `download` to `out` to its end, flushed.
pub async fn write_out(download: slack_core::api::Download, out: &mut tokio::fs::File) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;
    download.write_to(out).await?;
    Ok(out.flush().await?)
}

/// A parsed `/upload <path> [message]` command.
#[derive(Debug, PartialEq, Eq)]
pub struct UploadCommand {
    pub path: PathBuf,
    pub message: String,
}

/// Parse `/upload <path> [message]`; the path may be quoted and may start with `~`.
pub fn parse_upload(text: &str) -> Option<Result<UploadCommand, String>> {
    let rest = text.strip_prefix("/upload")?;
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let (raw, message) = if let Some(quoted) = rest.strip_prefix('"') {
        match quoted.split_once('"') {
            Some((p, m)) => (p, m),
            None => return Some(Err("missing closing quote".into())),
        }
    } else {
        rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
    };
    if raw.is_empty() {
        return Some(Err("usage: /upload <path> [message]".into()));
    }
    let path = match raw.strip_prefix('~') {
        Some(tail) => directories::UserDirs::new().map(|d| d.home_dir().join(tail.trim_start_matches('/'))).unwrap_or_else(|| PathBuf::from(raw)),
        None => PathBuf::from(raw),
    };
    Some(Ok(UploadCommand { path, message: message.trim().to_string() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server on this machine answering one request with `head` and `body`; its address.
    async fn serve_once(head: String, body: Vec<u8>) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = sock.read(&mut [0u8; 8192]).await;
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(&body).await;
        });
        base
    }

    #[tokio::test]
    async fn a_saved_file_is_written_whole_and_a_broken_download_leaves_nothing() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = slack_core::Client::new(slack_core::session::WorkspaceSession { url: "http://127.0.0.1:9/".into(), ..Default::default() }).unwrap();
        let dir = std::env::temp_dir().join(format!("ttyak-save-test-{}", std::process::id()));
        let file = |base: &str, name: &str| File { name: name.into(), url_private_download: Some(format!("{base}/x")), ..Default::default() };
        // Larger than any picture or snippet is read: saving has no cap.
        let body = vec![7u8; slack_core::api::PICTURE_MAX_BYTES + 1];
        let base = serve_once(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()), body.clone()).await;
        let path = save(client.clone(), file(&base, "big.bin"), dir.clone()).await.unwrap();
        assert!(std::fs::read(&path).unwrap() == body, "the whole file");
        // The answer ends early: no half file is left.
        let base = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n".into(), vec![1; 10]).await;
        assert!(save(client.clone(), file(&base, "cut.bin"), dir.clone()).await.is_err());
        assert!(!dir.join("cut.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ttyak-files-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unique_names() {
        let dir = scratch("unique");
        let name = |p: &PathBuf| p.file_name().unwrap().to_string_lossy().into_owned();
        let (p, _) = create_unique(&dir, "a.png").unwrap();
        assert_eq!(p, dir.join("a.png"));
        let (p, _) = create_unique(&dir, "a.png").unwrap();
        assert_eq!(p, dir.join("a (1).png"));
        let (p, _) = create_unique(&dir, "a.png").unwrap();
        assert_eq!(p, dir.join("a (2).png"));
        assert_eq!(name(&create_unique(&dir, "../../etc/passwd").unwrap().0), "passwd");
        assert_eq!(name(&create_unique(&dir, "..").unwrap().0), "file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_are_plain() {
        assert_eq!(sanitize_name(".bash_profile"), "_bash_profile");
        assert_eq!(sanitize_name("...hidden"), "_hidden");
        assert_eq!(sanitize_name(".."), "file");
        assert_eq!(sanitize_name(""), "file");
        assert_eq!(sanitize_name("a/b/c.txt"), "c.txt");
        assert_eq!(sanitize_name("a\\b\\c.txt"), "c.txt");
        assert_eq!(sanitize_name("a\u{0}b\n\u{1b}[31mc"), "a_b__[31mc");
        assert_eq!(sanitize_name("report.pdf."), "report.pdf");
        assert_eq!(sanitize_name("report.pdf "), "report.pdf");
        assert_eq!(sanitize_name("a:b.txt"), "a_b.txt");
        assert_eq!(sanitize_name("x.pdf:Zone.Identifier"), "x.pdf_Zone.Identifier");
        for reserved in ["CON", "con.txt", "NUL", "COM1.log", "lpt9", "Aux.tar.gz", "PRN"] {
            assert!(sanitize_name(reserved).starts_with('_'), "{reserved}");
        }
        for reserved in ["COM\u{b9}", "lpt\u{b2}.txt", "COM\u{b3}", "CONIN$", "conout$.log"] {
            assert!(sanitize_name(reserved).starts_with('_'), "{reserved}");
        }
        assert_eq!(sanitize_name("\u{202e}fdp.exe"), "_fdp.exe");
        assert_eq!(sanitize_name("a\u{200f}b\u{2066}c\u{feff}"), "a_b_c_");
        let long = format!("{}.tar.gz", "é".repeat(300));
        let cut = sanitize_name(&long);
        assert!(cut.ends_with("é.gz"), "{cut}");
        assert!(cut.len() <= 240, "{}", cut.len());
        assert!(sanitize_name(&"x".repeat(1000)).len() <= 240);
        assert_eq!(sanitize_name("console.txt"), "console.txt");
        assert_eq!(sanitize_name("report.pdf"), "report.pdf");
        assert_eq!(sanitize_name("日本語.txt"), "日本語.txt");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_name_is_not_followed() {
        let dir = scratch("link");
        let target = dir.join("elsewhere");
        std::os::unix::fs::symlink(&target, dir.join("report.pdf")).unwrap();
        let (p, _) = create_unique(&dir, "report.pdf").unwrap();
        assert_eq!(p, dir.join("report (1).pdf"));
        assert!(!target.exists(), "the link's target was created");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn files_inside_ttyaks_own_folders_are_recognised() {
        let dir = scratch("inside");
        let own = dir.join("config");
        std::fs::create_dir_all(own.join("p")).unwrap();
        std::fs::write(own.join("p/session.json"), "x").unwrap();
        std::fs::write(dir.join("photo.png"), "x").unwrap();
        let roots = [own.clone()];
        assert!(is_inside(&own.join("p/session.json"), &roots));
        assert!(is_inside(&own.join("p/../p/session.json"), &roots));
        assert!(!is_inside(&dir.join("photo.png"), &roots));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(own.join("p/session.json"), dir.join("innocent.png")).unwrap();
            assert!(is_inside(&dir.join("innocent.png"), &roots), "a link into the folder");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_fallback_folder_is_made_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("fallback");
        let fallback = dir.join("ttyak");
        std::fs::create_dir(&fallback).unwrap();
        std::fs::set_permissions(&fallback, std::fs::Permissions::from_mode(0o755)).unwrap();
        let other = dir.join("chosen");
        make_dir(&fallback, &[fallback.clone()]).unwrap();
        make_dir(&other, &[fallback.clone()]).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&fallback), 0o700);
        assert_ne!(mode(&other), 0o700, "a folder the user chose is made as it is");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_default_folder_is_never_home() {
        let home = PathBuf::from("/home/x");
        assert_eq!(default_download_dir(Some(PathBuf::from("/home/x/Dl")), Some(home.clone())), PathBuf::from("/home/x/Dl"));
        assert_eq!(default_download_dir(None, Some(home.clone())), home.join("ttyak"));
        assert_eq!(default_download_dir(Some(home.clone()), Some(home.clone())), home.join("ttyak"));
        assert_eq!(default_download_dir(None, None), std::env::temp_dir().join("ttyak"));
    }

    #[test]
    fn upload_commands() {
        assert_eq!(parse_upload("hello"), None);
        assert_eq!(parse_upload("/uploads x"), None);
        assert_eq!(parse_upload("/upload /tmp/a.png look at this").unwrap().unwrap(), UploadCommand { path: "/tmp/a.png".into(), message: "look at this".into() });
        assert_eq!(parse_upload("/upload \"/tmp/my file.png\"").unwrap().unwrap().path, PathBuf::from("/tmp/my file.png"));
        assert!(parse_upload("/upload").unwrap().is_err());
        assert!(parse_upload("/upload \"/tmp/x").unwrap().is_err());
        let home = parse_upload("/upload ~/pic.png").unwrap().unwrap().path;
        assert!(home.is_absolute() && home.ends_with("pic.png"));
    }
}
