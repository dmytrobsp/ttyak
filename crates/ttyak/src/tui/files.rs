//! Saving attachments and uploading local files.

use std::path::{Path, PathBuf};

use slack_core::types::File;

/// Where saved files go first: `$TTYAK_DOWNLOAD_DIR`, else `setting` (F6, `~` is home) when
/// set, else the user's downloads folder, else home.
pub fn download_dir(setting: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os("TTYAK_DOWNLOAD_DIR") {
        return PathBuf::from(dir);
    }
    if !setting.trim().is_empty() {
        return super::save::expand_home(setting.trim());
    }
    let dirs = directories::UserDirs::new();
    dirs.as_ref().and_then(|d| d.download_dir().map(Path::to_path_buf)).or_else(|| dirs.as_ref().map(|d| d.home_dir().to_path_buf())).unwrap_or_else(|| PathBuf::from("."))
}

/// `dir/name`, or `dir/stem (n).ext` for the first n that does not exist yet. The name is
/// reduced to its last path component so a remote name cannot escape `dir`.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let name = Path::new(name).file_name().and_then(|n| n.to_str()).filter(|n| !n.is_empty() && *n != "..").unwrap_or("file");
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/// Download one attachment into `dir`; returns where it was written.
pub async fn save(client: slack_core::Client, file: File, dir: PathBuf) -> anyhow::Result<PathBuf> {
    let url = file.url_private_download.as_deref().or(file.url_private.as_deref()).ok_or_else(|| anyhow::anyhow!("{} has no download URL", file.name))?;
    // Written as it arrives, never held in memory whole: a file may be as large as Slack allows.
    let download = client.download_stream(url).await?;
    tokio::fs::create_dir_all(&dir).await?;
    let path = unique_path(&dir, &file.name);
    let mut out = tokio::fs::File::create(&path).await?;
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

    #[test]
    fn unique_names() {
        let dir = std::env::temp_dir().join(format!("ttyak-files-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(unique_path(&dir, "a.png"), dir.join("a.png"));
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        assert_eq!(unique_path(&dir, "a.png"), dir.join("a (1).png"));
        std::fs::write(dir.join("a (1).png"), b"x").unwrap();
        assert_eq!(unique_path(&dir, "a.png"), dir.join("a (2).png"));
        assert_eq!(unique_path(&dir, "../../etc/passwd"), dir.join("passwd"));
        assert_eq!(unique_path(&dir, ".."), dir.join("file"));
        std::fs::remove_file(dir.join("a.png")).unwrap();
        std::fs::remove_file(dir.join("a (1).png")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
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
