//! ttyak — a native Slack client for the terminal.

mod auth;
mod check;
mod ctl;
mod install;
mod login_import;
mod login_watch;
mod pick;
mod qr;
mod status_file;
mod tui;
mod uninstall;
mod update;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use slack_core::profiles::{self, Dirs};
use slack_core::session::{self, Profile};

#[derive(Parser)]
#[command(name = "ttyak", version, about = "Native Slack client for the terminal")]
struct Cli {
    /// Session profile (separate accounts/workspace sets); without it the default profile
    /// (`ttyak profile default`), else `default`.
    #[arg(long, global = true)]
    profile: Option<String>,

    /// Workspace (team id or name) when the profile has several.
    #[arg(long, global = true)]
    team: Option<String>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in, sign out on this machine, or check the profile's sign-ins.
    Auth {
        #[command(subcommand)]
        cmd: AuthCmd,
    },
    /// List profiles, choose the default one, or remove one.
    Profile {
        #[command(subcommand)]
        cmd: ProfileCmd,
    },
    /// Delete everything ttyak wrote to this machine: every profile's sign-ins, settings, logs,
    /// drafts. Files you saved from messages stay.
    Purge {
        /// Do not ask.
        #[arg(long)]
        yes: bool,
    },
    /// Remove ttyak installed by the install script: the program, the line or entry that put it on PATH and,
    /// unless you keep it, everything `purge` deletes (it asks which). Installed by a package manager: shows that
    /// manager's command.
    Uninstall {
        /// Do not ask: removes the data too, unless --keep-data.
        #[arg(long)]
        yes: bool,
        /// Keep the settings, sign-ins and drafts.
        #[arg(long)]
        keep_data: bool,
    },
    /// Scriptable commands (used for automation and end-to-end tests).
    Ctl {
        #[command(subcommand)]
        cmd: ctl::Ctl,
    },
}

#[derive(Subcommand)]
enum AuthCmd {
    /// Sign the profile in (a new profile name makes that profile). Without flags a guide lists the
    /// Slack sign-ins of your browsers to pick from, and the ways to sign in afresh: with a code
    /// from your email, in your browser, or by pasting a cookie.
    Login {
        /// The workspace (acme, acme.slack.com or a link from the browser). In a terminal the ways
        /// to sign in to it are listed (the browsers signed in to it, a code from your email, your
        /// browser, a pasted cookie); without one the `d` cookie is read from standard input.
        #[arg(long, value_name = "URL")]
        workspace: Option<String>,
        /// Value of the browser's `d` cookie for slack.com, or `-` to read it from standard input.
        /// A value here is visible to every user of the computer (process list) and ends up in your
        /// shell history: prefer `-`, the TTYAK_COOKIE_D variable or the prompt.
        #[arg(long)]
        cookie: Option<String>,
        /// Take the session from a browser you are signed in to Slack with (read-only).
        #[arg(long, value_enum, value_name = "BROWSER")]
        from_browser: Option<login_import::Source>,
        /// With --from-browser: the browser profile folder to read, or a folder of profiles (default:
        /// all of them). Several signing in as different people: you are asked which.
        #[arg(long, value_name = "DIR", requires = "from_browser")]
        browser_profile: Option<std::path::PathBuf>,
        /// Sign in with the code Slack emails to this address (scan the QR code or open the link,
        /// ask for the code, type it here). Without a terminal the link is printed, the code is read
        /// from standard input and every workspace that can be used is signed in to.
        #[arg(long, value_name = "ADDRESS", conflicts_with_all = ["workspace", "cookie", "from_browser"])]
        email: Option<String>,
    },
    /// Forget sign-ins on this machine (Slack is not signed out): in a terminal the profile's are
    /// listed to choose from; --team or --all for scripts.
    Logout {
        /// Every workspace of the profile.
        #[arg(long)]
        all: bool,
    },
    /// Each workspace of the profile: who you are, where the session came from, whether it works.
    Status,
}

#[derive(Subcommand)]
enum ProfileCmd {
    /// Every profile (★ the default) with its workspaces.
    List,
    /// Make plain `ttyak` (and `auth`, `ctl`) use this profile.
    Default { name: String },
    /// Delete a profile's sign-ins and cache (drafts and sidebar layout stay).
    Remove {
        name: String,
        /// Do not ask.
        #[arg(long)]
        yes: bool,
    },
}

/// Log targets of the websocket library that print secrets: the handshake request (the token in its address, the
/// session cookie) and, at trace, every frame (the gateway's `reconnect_url` carries the token; messages their
/// text). Off unless `TTYAK_LOG` names them itself.
const SECRET_LOG_TARGETS: &[&str] = &["tungstenite::handshake::client", "tungstenite::client", "tungstenite::protocol"];

/// The log filter: `TTYAK_LOG`'s (`env`), else ttyak's info, with [`SECRET_LOG_TARGETS`] off.
fn log_filter(env: Option<&str>) -> String {
    let base = env.map(str::trim).filter(|e| !e.is_empty()).unwrap_or("ttyak=info,slack_core=info,huddle=info");
    let mut filter = base.to_string();
    for target in SECRET_LOG_TARGETS.iter().filter(|t| !base.split(',').any(|d| d.trim().starts_with(&format!("{t}=")) || d.trim() == **t)) {
        filter += &format!(",{target}=off");
    }
    filter
}

/// The log file in `dir` (made owner-only, and the file too, also when they exist already), open for appending.
fn open_log(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    session::create_private_dir(dir)?;
    session::open_private_append(&dir.join("ttyak.log"))
}

/// Narrows what an older ttyak made wider: every profile's cache folder and log, the config folder, `keys.toml` and
/// the themes folder (owner-only: 0700 / 0600; nothing is made that is not there).
fn narrow_old(config: &std::path::Path, cache: &std::path::Path) {
    let private_dir = |d: &std::path::Path| {
        let _ = session::create_private_dir(d);
    };
    // Only what exists: a missing folder or file is not made here.
    if cache.is_dir() {
        private_dir(cache);
        for profile in std::fs::read_dir(cache).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            private_dir(&profile.path());
            let log = profile.path().join("ttyak.log");
            if log.is_file() {
                let _ = session::open_private_append(&log);
            }
        }
    }
    if config.is_dir() {
        private_dir(config);
        if config.join("themes").is_dir() {
            private_dir(&config.join("themes"));
        }
        let keys = config.join("keys.toml");
        if keys.is_file() && !keys.is_symlink() {
            // `open_private_append` narrows the file it opens and writes nothing.
            let _ = session::open_private_append(&keys);
        }
    }
}

fn init_logging(profile: &str) -> Result<()> {
    let dir = session::cache_dir(profile)?;
    if let Some(d) = session::project_dirs() {
        narrow_old(d.config_dir(), d.cache_dir());
    }
    let file = open_log(&dir)?;
    let _ = tui::terminal::STDERR_LOG.set(dir.join("ttyak.log"));
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_new(log_filter(std::env::var("TTYAK_LOG").ok().as_deref())).unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(log_filter(None))),
        )
        .with_writer(std::sync::Mutex::new(file))
        .with_ansi(false)
        .init();
    Ok(())
}

#[cfg(feature = "dhat-heap")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

fn main() -> Result<()> {
    // glibc gives every thread that allocates its own arena and keeps what is freed in it: with
    // a thread per core that held megabytes ttyak no longer used. Two are plenty for a terminal
    // client; this has to happen before the runtime starts its threads.
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: mallopt only adjusts an allocator setting; no thread is running yet.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    // macOS: the main thread runs its run loop instead, which the Notification Center answers through (clicks).
    #[cfg(target_os = "macos")]
    return tui::notify::mac::with_run_loop(move || run_to_the_end(runtime))?;
    #[cfg(not(target_os = "macos"))]
    run_to_the_end(runtime)
}

/// How long ttyak's exit waits for blocking work still under way (an internal timing: a system call that hangs, such as
/// a Windows toast call, must not hold the exit).
const EXIT_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// [`run`] on `runtime`, which then gets [`EXIT_WAIT`] for its blocking work to end, and an update being put in place
/// all the time it takes (after a panic too, which then goes on).
fn run_to_the_end(runtime: tokio::runtime::Runtime) -> Result<()> {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| runtime.block_on(run())));
    runtime.shutdown_timeout(EXIT_WAIT);
    if update::install_under_way() {
        eprintln!("{}", tui::i18n::tr(tui::update_view::FINISHING));
    }
    update::finish_installs();
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

async fn run() -> Result<()> {
    #[cfg(feature = "dhat-heap")]
    let _profiler = dhat::Profiler::new_heap();
    // rustls and reqwest are built without a crypto provider of their own (one fewer to carry):
    // ring, as webrtc uses, is the one for every TLS connection.
    let _ = rustls::crypto::ring::default_provider().install_default();
    // The copy a self-update renamed aside (Windows), once it is no longer running.
    update::remove_old_copies();
    let cli = Cli::parse();
    let dirs = Dirs::system()?;
    let profile = match cli.profile {
        Some(name) => name,
        None => profiles::default_name(&dirs),
    };
    profiles::valid_name(&profile)?;
    // Only what works on a signed-in profile logs: a mistyped profile name leaves no folder.
    let logs = matches!(cli.command, None | Some(Command::Ctl { .. }) | Some(Command::Auth { cmd: AuthCmd::Status | AuthCmd::Logout { .. } }));
    let session_file = dirs.config.join(&profile).join("session.json");
    let logging = logs && session_file.is_file();
    if logging {
        init_logging(&profile)?;
    }
    match cli.command {
        Some(Command::Auth { cmd }) => match cmd {
            AuthCmd::Login { workspace, cookie, from_browser, browser_profile, email } => auth::login(&profile, auth::LoginFlags { workspace, cookie, from_browser, browser_profile, email }).await,
            AuthCmd::Logout { all } => auth::logout(&profile, cli.team.as_deref(), all).await,
            AuthCmd::Status => auth::status(&profile).await,
        },
        Some(Command::Profile { cmd }) => profile_command(&dirs, cmd),
        Some(Command::Purge { yes }) => purge_command(&dirs, yes),
        Some(Command::Uninstall { yes, keep_data }) => uninstall::command(&dirs, yes, keep_data),
        Some(Command::Ctl { cmd }) => ctl::run(&profile, cli.team.as_deref(), cmd).await,
        None => {
            let mut p = Profile::read_or_new(&session_file)?;
            // No sign-ins yet: the guide first (in a terminal), then the TUI if it saved any.
            let just_signed_in = p.workspaces.is_empty();
            if just_signed_in {
                if !pick::interactive() {
                    bail!("profile {profile} has no sign-ins — ttyak auth login");
                }
                if auth::guide(&profile).await? == 0 {
                    return Ok(());
                }
                if !logging {
                    init_logging(&profile)?;
                }
                p = Profile::load(&profile)?;
            }
            // --team naming a workspace with two accounts asks which one (in a terminal).
            let account = match cli.team.as_deref() {
                Some(t) => match auth::pick_account(&p, &profile, t)? {
                    Some(w) => Some((w.team_id.clone(), w.user_id.clone())),
                    None => return Ok(()),
                },
                None => None,
            };
            // Sessions that have ended are offered a fix (or skipped) before the app starts; the ones the guide has
            // just signed in to were checked with Slack a moment ago.
            let (p, signed_out) = if just_signed_in {
                (p, Default::default())
            } else {
                let Some(checked) = auth::at_start(&profile, p).await? else { return Ok(()) };
                checked
            };
            // Held while ttyak runs so the profile is not removed under it; a second ttyak on the
            // same profile runs without it.
            let _lock = profiles::lock(&dirs, &profile).ok().flatten();
            tui::notify::use_profile(&profile);
            // Only the ttyak that holds the profile writes its status file (a second one would take it away).
            let _status = _lock.as_ref().map(|_| status_file::start(&profile));
            tui::event_loop::run(p, account.as_ref().map(|(t, u)| (t.as_str(), u.as_str())), signed_out).await
        }
    }
}

/// `ttyak purge`: lists, asks, then deletes ttyak's folders and temporary leftovers.
fn purge_command(dirs: &Dirs, yes: bool) -> Result<()> {
    refuse_while_running(dirs)?;
    let targets = purge_targets(dirs);
    if targets.is_empty() {
        println!("nothing to delete");
        return Ok(());
    }
    eprintln!("This deletes everything ttyak wrote (files you saved from messages stay):");
    list_purge_targets(&targets);
    if !auth::confirm("Delete all of this?", yes)? {
        println!("nothing deleted");
        return Ok(());
    }
    let failed = delete_purge_targets(&targets);
    if failed > 0 {
        bail!("{failed} of {} could not be deleted (see above); quit what uses them and run purge again", targets.len());
    }
    Ok(())
}

/// Refuses while a ttyak runs on any profile: its folders are not deleted under it.
fn refuse_while_running(dirs: &Dirs) -> Result<()> {
    let running = profiles::running_profiles(dirs);
    if !running.is_empty() {
        bail!("ttyak is running (profile {}) — quit it first", running.join(", "));
    }
    Ok(())
}

/// What `ttyak purge` deletes: ttyak's folders, Windows' roaming data folder, this user's leftovers in the temporary
/// folder.
fn purge_targets(dirs: &Dirs) -> Vec<std::path::PathBuf> {
    // Windows' roaming data folder.
    let mut more: Vec<std::path::PathBuf> = Dirs::roaming_data().into_iter().collect();
    // The status files of runs that did not quit cleanly.
    more.extend(status_file::runtime_folder_of_the_user());
    // Only this user's leftovers in a shared temporary folder.
    #[cfg(unix)]
    // SAFETY: getuid only returns the real user id of this process; it cannot fail.
    let owner = Some(unsafe { libc::getuid() });
    #[cfg(not(unix))]
    let owner = None;
    profiles::purge_targets(dirs, &more, &std::env::temp_dir(), owner)
}

/// Prints `targets`, one a line, saying which are links.
fn list_purge_targets(targets: &[std::path::PathBuf]) {
    for path in targets {
        match profiles::link_target(path) {
            Some(to) => eprintln!("  {} (a link: only the link, not {})", path.display(), to.display()),
            None => eprintln!("  {}", path.display()),
        }
    }
}

/// Deletes `targets`, saying how each went, then on Windows the ttyak folders they were in once empty; returns how
/// many targets could not be deleted.
fn delete_purge_targets(targets: &[std::path::PathBuf]) -> usize {
    let (mut deleted, mut failed) = (Vec::new(), Vec::new());
    for (path, result) in profiles::purge(targets) {
        match result {
            Ok(None) => println!("deleted {}", path.display()),
            Ok(Some(to)) => println!("removed the link {} (its target {} was left)", path.display(), to.display()),
            Err(e) => {
                eprintln!("could not delete {}: {e}", path.display());
                failed.push(path);
                continue;
            }
        }
        deleted.push(path);
    }
    uninstall::remove_emptied_parents(&deleted, &failed);
    failed.len()
}

/// `ttyak profile …`: reads and removes local files only.
fn profile_command(dirs: &Dirs, cmd: ProfileCmd) -> Result<()> {
    match cmd {
        ProfileCmd::List => {
            let names = profiles::list(dirs);
            if names.is_empty() {
                println!("no profiles yet — ttyak auth login");
            }
            let default = profiles::default_name(dirs);
            for name in names {
                println!("{} {name}", if name == default { '★' } else { ' ' });
                match Profile::read(&dirs.config.join(&name).join("session.json")) {
                    Ok(p) if p.workspaces.is_empty() => println!("    no sign-ins"),
                    Ok(p) => {
                        for w in &p.workspaces {
                            println!("    {} (as {})", w.team_name, w.user_name);
                        }
                    }
                    Err(e) => println!("    cannot read its session.json: {e:#}"),
                }
            }
            // Sign-ins in a folder whose name ttyak no longer takes as a profile's (an earlier version took any).
            for (name, why) in profiles::skipped(dirs) {
                println!("skipped {name}: {why}");
            }
            Ok(())
        }
        ProfileCmd::Default { name } => {
            profiles::set_default(dirs, &name)?;
            println!("plain ttyak now uses profile {name}");
            Ok(())
        }
        ProfileCmd::Remove { name, yes } => {
            let gone = profiles::removable(dirs, &name)?;
            eprintln!("This deletes (drafts and sidebar layout stay):");
            for path in &gone {
                eprintln!("  {}", path.display());
            }
            if !auth::confirm(&format!("Remove profile {name}?"), yes)? {
                println!("nothing removed");
                return Ok(());
            }
            for path in profiles::remove(dirs, &name)? {
                println!("removed {}", path.display());
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn older_wider_files_are_narrowed_at_start() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("ttyak-narrow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (config, cache) = (root.join("config"), root.join("cache"));
        let set = |p: &std::path::Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        std::fs::create_dir_all(cache.join("other")).unwrap();
        std::fs::create_dir_all(config.join("themes")).unwrap();
        std::fs::write(cache.join("other/ttyak.log"), "x").unwrap();
        std::fs::write(config.join("keys.toml"), "x").unwrap();
        for d in [&root, &config, &cache, &cache.join("other"), &config.join("themes")] {
            set(d, 0o755);
        }
        set(&cache.join("other/ttyak.log"), 0o644);
        set(&config.join("keys.toml"), 0o644);
        super::narrow_old(&config, &cache);
        assert_eq!(mode(&cache.join("other")), 0o700);
        assert_eq!(mode(&cache.join("other/ttyak.log")), 0o600);
        assert_eq!(mode(&config), 0o700);
        assert_eq!(mode(&config.join("themes")), 0o700);
        assert_eq!(mode(&config.join("keys.toml")), 0o600);
        assert!(!cache.join("missing").exists() && !config.join("other.toml").exists(), "nothing is made");
        set(&root, 0o700);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_log_and_its_folder_are_owner_only_also_when_they_exist() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        struct Root(std::path::PathBuf);
        impl Drop for Root {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = Root(std::env::temp_dir().join(format!("ttyak-log-test-{}", std::process::id())));
        let dir = root.0.join("cache").join("work");
        let log = dir.join("ttyak.log");
        drop(super::open_log(&dir).unwrap());
        assert_eq!((mode(&dir), mode(&log)), (0o700, 0o600));
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o644)).unwrap();
        drop(super::open_log(&dir).unwrap());
        assert_eq!((mode(&dir), mode(&log)), (0o700, 0o600), "an old log is narrowed");
    }

    #[test]
    fn the_websocket_handshake_is_never_logged_unless_asked_for() {
        let directives = |f: &str| f.split(',').map(str::to_string).collect::<Vec<_>>();
        for env in [None, Some(""), Some("trace"), Some("ttyak=debug,tungstenite=trace")] {
            let f = super::log_filter(env);
            assert!(directives(&f).contains(&"tungstenite::handshake::client=off".to_string()), "{env:?}: {f}");
            assert!(directives(&f).contains(&"tungstenite::client=off".to_string()), "{env:?}: {f}");
            // Every frame, at trace: the gateway's `reconnect_url` carries the token, messages their text.
            assert!(directives(&f).contains(&"tungstenite::protocol=off".to_string()), "{env:?}: {f}");
            assert!(tracing_subscriber::EnvFilter::try_new(&f).is_ok(), "{f}");
        }
        assert!(super::log_filter(None).starts_with("ttyak=info,slack_core=info,huddle=info"));
        assert!(super::log_filter(Some("trace")).starts_with("trace,"));
        // Named on purpose: as asked.
        let f = super::log_filter(Some("tungstenite::handshake::client=trace"));
        assert!(!f.contains("tungstenite::handshake::client=off") && f.contains("tungstenite::client=off"), "{f}");
    }
}
