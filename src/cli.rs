//! Command-line interface (also the entry point of the resident engine and the GUI).
use crate::config::{self, Config, Mode};
use crate::core::Core;
use crate::{convert, daemon, media, model, ocr, search, sft};
use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(name = "namelia", version, about = "ローカルAIで画像・動画を自動命名＆自然文検索 / Local AI naming & search for images and videos")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(hide = true)]
    UpdateCheck,
    #[command(hide = true)]
    UpdatePrepare { tag: String, root: PathBuf, pid: u32 },
    #[command(hide = true)]
    UpdateApply { pid: u32, root: PathBuf, work: PathBuf, helper_dir: PathBuf },
    /// Resident menu-bar app (watcher + search UI). Default when no command is given.
    App,
    /// Resident watcher without UI.
    Daemon,
    /// Propose names (dry run); `--apply` renames.
    Name {
        files: Vec<PathBuf>,
        #[arg(long)]
        apply: bool,
        /// Show model details (OCR scores, candidates, probabilities).
        #[arg(short, long)]
        verbose: bool,
        /// Machine-readable output (used by the app): name, options, ctx.
        #[arg(long)]
        json: bool,
    },
    /// Rename a file to a chosen name (keeps history so it can be restored).
    Rename {
        file: PathBuf,
        #[arg(long)]
        to: String,
    },
    /// Send a control command to the running daemon: status | pause | resume | reload | log
    Ctl { cmd: String },
    /// Record that a search result was opened (feedback for SFT; used by the app).
    #[command(hide = true)]
    Opened {
        #[arg(long)]
        query: String,
        #[arg(long)]
        path: String,
        #[arg(long)]
        shown: Vec<String>,
    },
    /// Natural-language search (Japanese / English).
    Search {
        query: Vec<String>,
        #[arg(short = 'n', long, default_value_t = 10)]
        limit: usize,
        /// Search indexed files in this folder and its subfolders.
        #[arg(long)]
        folder: Option<PathBuf>,
        /// Restrict the result to images or videos.
        #[arg(long, value_enum)]
        media: Option<search::SearchMedia>,
        /// Also include matching folders alongside file hits.
        #[arg(long)]
        include_folders: bool,
        /// Also search ordinary files outside the current media type.
        #[arg(long)]
        include_files: bool,
        /// Include additional file extensions such as .log.
        #[arg(long)]
        include_other_extensions: bool,
        /// Reveal result N in Finder (records it as positive feedback).
        #[arg(long)]
        open: Option<usize>,
        #[arg(long)]
        json: bool,
    },
    /// Restore the original name (and original bytes for converted files).
    Restore {
        files: Vec<PathBuf>,
        /// Undo the last N operations instead.
        #[arg(long)]
        last: Option<usize>,
        /// Undo one history entry (and later changes to the same file).
        #[arg(long)]
        id: Option<i64>,
    },
    /// Show rename / convert history.
    History {
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// List files in a folder that could be named (for a bulk dry run).
    Scan {
        dir: PathBuf,
        /// Include files that already have a human-made name.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
    },
    /// Convert a file to another format (protected: original kept in backups).
    Convert { file: PathBuf, ext: String },
    /// Print OCR lines (debug).
    Ocr { file: PathBuf },
    /// Settings.
    Config {
        #[command(subcommand)]
        action: ConfigCmd,
    },
    /// Switch model: standard (d1-omni-600M) | advanced (d1-2B).
    Mode { mode: String },
    /// Check dependencies and download / warm up the model.
    Setup,
    /// Daemon status.
    Status,
    /// Install / remove the login item (LaunchAgent).
    Install,
    Uninstall,
    /// Supervised fine-tuning data collected from your corrections.
    Sft {
        #[command(subcommand)]
        action: SftCmd,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    Show,
    Path,
    /// e.g. `namelia config set convert_on_extension_change true`
    Set { key: String, value: String },
    /// Print the whole config as JSON.
    Json,
    /// Report whether a fresh desktop profile needs a model choice and the memory recommendation.
    SearchSetup,
    /// Replace the config with JSON read from stdin (validated), then reload the daemon.
    ApplyJson,
}

#[derive(Subcommand)]
enum SftCmd {
    Stats,
    Export { out: PathBuf },
}

pub fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn notify_daemon_reload() {
    let _ = daemon::client(&json!({"cmd": "reload"}));
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd.unwrap_or(Cmd::App) {
        Cmd::UpdateCheck => println!("{}", serde_json::to_string(&crate::update::check()?)?),
        Cmd::UpdatePrepare { tag, root, pid } => crate::update::prepare(&tag, &root, pid)?,
        Cmd::UpdateApply { pid, root, work, helper_dir } => crate::update::apply(pid, &root, &work, &helper_dir)?,
        Cmd::App => {
            #[cfg(feature = "gui")]
            {
                return crate::gui::launch(crate::gui::Launch::default());
            }
            #[cfg(all(windows, not(feature = "gui")))]
            {
                let status = crate::platform::command(gui_exe()?).status().context("launch Namelia")?;
                anyhow::ensure!(status.success(), "Namelia exited with {status}");
                return Ok(());
            }
            #[allow(unreachable_code)]
            {
                let core = Arc::new(Core::new()?);
                #[cfg(all(feature = "tray", target_os = "macos"))]
                {
                    crate::tray::run(core)?;
                }
                #[cfg(not(all(feature = "tray", target_os = "macos")))]
                {
                    daemon::run_resident(core)?;
                }
            }
        }
        Cmd::Daemon => daemon::run_resident(Arc::new(Core::new()?))?,
        Cmd::Name { files, apply, verbose, json: as_json } => {
            let mut local: Option<Core> = None;
            let mut out_json = Vec::new();
            for f in files {
                let f = crate::fsutil::canon(&f).with_context(|| f.display().to_string())?;
                let t = std::time::Instant::now();
                let res = match daemon::client(&json!({"cmd": "name", "path": f, "apply": apply})) {
                    Some(r) => r,
                    None => {
                        let core = match &local {
                            Some(c) => c,
                            None => local.insert(Core::new()?),
                        };
                        core.name_file(&f, apply).map(|(p, n)| daemon::name_json(&core.cfg_snapshot(), &p, n))
                    }
                };
                if as_json {
                    out_json.push(match res {
                        Ok(mut v) => {
                            v["path"] = json!(f);
                            v
                        }
                        Err(e) => json!({"path": f, "error": format!("{e:#}")}),
                    });
                    continue;
                }
                let res = res.map(|v| (v["name"].as_str().unwrap_or("").to_string(), v["new_path"].as_str().map(PathBuf::from), v["ctx"].clone()));
                match res {
                    Ok((name, new, ctx)) => {
                        let arrow = if apply { "→" } else { "⇢" };
                        let shown = new.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or(name);
                        println!("{} {arrow} {}  ({:.2}s)", f.file_name().unwrap().to_string_lossy(), shown, t.elapsed().as_secs_f32());
                        if verbose {
                            println!("{}", serde_json::to_string_pretty(&ctx)?);
                        }
                    }
                    Err(e) => eprintln!("{}: {e:#}", f.display()),
                }
            }
            if as_json {
                println!("{}", serde_json::to_string(&out_json)?);
            } else if !apply {
                eprintln!("(dry run — add --apply to rename)");
            }
        }
        Cmd::Search { query, limit, folder, media, include_folders, include_files, include_other_extensions, open, json: as_json } => {
            let q = query.join(" ");
            if q.trim().is_empty() {
                bail!("empty query");
            }
            let t = std::time::Instant::now();
            let folder = folder.map(|f| crate::fsutil::canon(&f)).transpose()?;
            let scope = search::SearchScope { folder, media, include_folders, include_files, include_other_extensions };
            let (hits, local) = match daemon::client(&json!({"cmd": "search", "query": q, "limit": limit, "scope": scope})) {
                Some(r) => (serde_json::from_value::<Vec<serde_json::Value>>(r?["hits"].clone())?, None),
                None => {
                    let core = Core::new()?;
                    let h = core.search(&q, limit, &scope)?;
                    (h.iter().map(|x| serde_json::to_value(x).unwrap()).collect(), Some(core))
                }
            };
            if as_json {
                println!("{}", serde_json::to_string_pretty(&hits)?);
            } else {
                if hits.is_empty() {
                    println!("一致なし / no matches");
                }
                for (i, h) in hits.iter().enumerate() {
                    println!(
                        "{:>2}. {:>3.0}%  {}",
                        i + 1,
                        h["score"].as_f64().unwrap_or(0.0) * 100.0,
                        h["path"].as_str().unwrap_or("")
                    );
                }
                eprintln!("({:.2}s)", t.elapsed().as_secs_f32());
            }
            if let Some(n) = open {
                let h = hits.get(n.saturating_sub(1)).context("no such result")?;
                let path = h["path"].as_str().unwrap_or("").to_string();
                crate::platform::reveal(std::path::Path::new(&path));
                let shown: Vec<String> = hits.iter().filter_map(|h| h["path"].as_str().map(String::from)).collect();
                match local {
                    Some(core) => core.record_open(&q, &path, &shown),
                    None => {
                        let _ = daemon::client(&json!({"cmd": "opened", "query": q, "path": path, "shown": shown}));
                    }
                }
            }
        }
        Cmd::Rename { file, to } => {
            let core = Core::new()?;
            let new = core.rename_to(&file, &to)?;
            println!("{}", new.display());
        }
        Cmd::Ctl { cmd } => match daemon::client(&json!({"cmd": cmd})) {
            Some(r) => println!("{}", serde_json::to_string(&r?)?),
            None => bail!("daemon not running"),
        },
        Cmd::Opened { query, path, shown } => {
            Core::new()?.record_open(&query, &path, &shown);
        }
        Cmd::Restore { files, last, id } => {
            let core = Core::new()?;
            if let Some(id) = id {
                println!("{}", core.restore_entry(id)?.display());
            } else if let Some(n) = last {
                for (from, to) in core.undo_last(n)? {
                    println!("{} → {}", from.display(), to.display());
                }
            } else {
                if files.is_empty() {
                    bail!("give files to restore, or --last N");
                }
                let mut failures = Vec::new();
                for f in files {
                    match core.restore_file(&f) {
                        Ok(to) => println!("{} → {}", f.display(), to.display()),
                        Err(e) => failures.push(format!("{}: {e:#}", f.display())),
                    }
                }
                if !failures.is_empty() {
                    bail!("{}", failures.join("\n"));
                }
            }
        }
        Cmd::History { limit, json: true } => {
            let core = Core::new()?;
            let db = core.db.lock().unwrap();
            let rows = db.history(limit, true)?;
            // Only the newest live entry of each file can be undone on its own; older ones
            // undo everything after them too (restore --id handles that).
            let out: Vec<_> = rows
                .iter()
                .map(|h| {
                    let row = db.by_id(h.file_id).ok().flatten();
                    let (current, status) = crate::core::history_current_path(h, row.as_ref());
                    json!({
                        "id": h.id,
                        "action": h.action,
                        "from": h.from_path.file_name().map(|n| n.to_string_lossy().to_string()),
                        "to": h.to_path.file_name().map(|n| n.to_string_lossy().to_string()),
                        "dir": h.to_path.parent(),
                        "current": current,
                        "exists": status.is_ok(),
                        "ts": h.ts,
                        "undone": h.undone,
                    })
                })
                .collect();
            println!("{}", serde_json::to_string(&out)?);
        }
        Cmd::Scan { dir, all, json: as_json } => {
            let core = Core::new()?;
            let files = core.scan_folder(&dir, !all)?;
            if as_json {
                println!("{}", serde_json::to_string(&files)?);
            } else {
                for f in files {
                    println!("{}", f.display());
                }
            }
        }
        Cmd::History { limit, json: false } => {
            let core = Core::new()?;
            for h in core.db.lock().unwrap().history(limit, true)? {
                let ts = chrono::DateTime::from_timestamp(h.ts, 0)
                    .map(|d| d.with_timezone(&chrono::Local).format("%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                println!(
                    "{ts} {:<8}{} {} → {}",
                    h.action,
                    if h.undone { " (undone)" } else { "" },
                    h.from_path.display(),
                    h.to_path.file_name().unwrap_or_default().to_string_lossy()
                );
            }
        }
        Cmd::Convert { file, ext } => {
            let (out, backup) = convert::convert_manual(&file, &ext)?;
            println!("{} → {}\n(original kept: {})", file.display(), out.display(), backup.display());
        }
        Cmd::Ocr { file } => {
            for l in ocr::recognize(&file)? {
                println!("{:.2} h={:.3} {}", l.conf, l.height, l.text);
            }
        }
        Cmd::Config { action } => match action {
            ConfigCmd::Show => print!("{}", toml::to_string_pretty(&Config::load()?)?),
            ConfigCmd::Path => println!("{}", config::config_path().display()),
            ConfigCmd::Json => println!("{}", serde_json::to_string(&Config::load()?)?),
            ConfigCmd::SearchSetup => println!("{}", serde_json::to_string(&Config::load()?.search_setup())?),
            ConfigCmd::ApplyJson => {
                let mut buf = String::new();
                std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf)?;
                let c: Config = serde_json::from_str(&buf).context("invalid settings JSON")?;
                c.save()?;
                notify_daemon_reload();
                println!("ok");
            }
            ConfigCmd::Set { key, value } => {
                let c = Config::load()?.set_key(&key, &value)?;
                c.save()?;
                notify_daemon_reload();
                println!("{key} = {value}");
            }
        },
        Cmd::Mode { mode } => {
            let mut c = Config::load()?;
            c.mode = match mode.as_str() {
                "standard" | "std" | "600m" => Mode::Standard,
                "advanced" | "adv" | "2b" => Mode::Advanced,
                _ => bail!("mode must be standard or advanced"),
            };
            c.save()?;
            notify_daemon_reload();
            println!("mode = {:?} ({})", c.mode, c.active_model().hf);
        }
        Cmd::Setup => setup()?,
        Cmd::Status => match daemon::client(&json!({"cmd": "status"})) {
            Some(r) => println!("{}", r?["status"].as_str().unwrap_or("")),
            None => println!("daemon not running (start: namelia app)\n{}", Core::new()?.status()),
        },
        Cmd::Install => install()?,
        Cmd::Uninstall => uninstall()?,
        Cmd::Sft { action } => {
            let core = Core::new()?;
            let db = core.db.lock().unwrap();
            match action {
                SftCmd::Stats => {
                    let fb = db.feedback()?;
                    let naming = fb.iter().filter(|x| x.0 == "naming").count();
                    let search = fb.iter().filter(|x| x.0 == "search").count();
                    println!("naming corrections: {naming}\nsearch clicks: {search}");
                }
                SftCmd::Export { out } => {
                    let n = sft::export(&db, &out)?;
                    println!("{n} examples → {}", out.display());
                }
            }
        }
    }
    Ok(())
}

fn setup() -> Result<()> {
    let cfg = Config::load()?;
    println!("config: {}", config::config_path().display());
    let server = model::llama_server_path(&cfg);
    let ver = crate::platform::command(&server).arg("--version").output();
    match ver {
        Ok(o) => {
            let s = String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
            println!("llama-server ({}): {}", server.display(), s.lines().find(|l| l.starts_with("version")).unwrap_or("?"));
        }
        Err(_) if cfg!(windows) => println!("llama-server: NOT FOUND — expected llama\\llama-server.exe next to Namelia.exe"),
        Err(_) => println!("llama-server: NOT FOUND — reinstall Namelia (it is bundled), or install llama.cpp >= v1.0.0"),
    }
    println!(
        "ffmpeg: {}",
        if media::has_tool("ffmpeg") {
            "ok (video audio analysis and format conversion)"
        } else if cfg!(windows) {
            "not installed — videos use frames only; install for audio analysis and conversion (winget install ffmpeg)"
        } else {
            "not installed (optional) — brew install ffmpeg to convert more video formats"
        }
    );
    println!("GPU layers: {} ({})", cfg.model.gpu_layers, if cfg.model.gpu_layers == 0 { "CPU / RAM only" } else { "GPU" });
    for (purpose, repo, manager) in [
        ("naming", &cfg.title_model().hf, model::ModelManager::for_titles()),
        ("search", &cfg.active_model().hf, model::ModelManager::new()),
    ] {
        println!("{purpose} model: {repo} — loading (first run downloads it)…");
        let t = std::time::Instant::now();
        manager.warm(&cfg)?;
        println!("{purpose} model ready in {:.1}s", t.elapsed().as_secs_f32());
        manager.shutdown();
    }
    Ok(())
}

#[cfg(target_os = "macos")]
const LABEL: &str = "dev.namelia.agent";

#[cfg(target_os = "macos")]
fn plist_path() -> PathBuf {
    dirs::home_dir().unwrap().join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
}

/// Windows: the desktop app next to this CLI (Namelia.exe + namelia-cli.exe in the release zip).
#[cfg(windows)]
fn gui_exe() -> Result<PathBuf> {
    let dir = crate::platform::exe_dir().context("no exe dir")?;
    ["Namelia.exe", "namelia-gui.exe"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.is_file())
        .context("Namelia.exe not found next to namelia-cli.exe")
}

#[cfg(windows)]
fn install() -> Result<()> {
    let exe = gui_exe()?;
    crate::platform::register_shell(&exe)?;
    crate::platform::set_login_item(Some(&exe))?;
    println!("registered Explorer menu, namelia:// and start at sign-in for {}", exe.display());
    Ok(())
}

#[cfg(windows)]
fn uninstall() -> Result<()> {
    crate::platform::unregister_shell();
    println!("removed Explorer menu, namelia:// and the sign-in item");
    Ok(())
}


#[cfg(target_os = "macos")]
fn install() -> Result<()> {
    let exe = std::env::current_exe()?;
    let path_env = std::env::var("PATH").unwrap_or_default();
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{}</string><string>app</string></array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ProcessType</key><string>Interactive</string>
  <key>EnvironmentVariables</key><dict><key>PATH</key><string>{}</string></dict>
  <key>StandardErrorPath</key><string>{}</string>
  <key>StandardOutPath</key><string>{}</string>
</dict></plist>
"#,
        exe.display(),
        path_env,
        config::log_path("namelia.log").display(),
        config::log_path("namelia.log").display()
    );
    let p = plist_path();
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, plist)?;
    let uid = unsafe { libc::getuid() };
    let _ = std::process::Command::new("launchctl").args(["bootout", &format!("gui/{uid}/{LABEL}")]).output();
    let st = std::process::Command::new("launchctl").args(["bootstrap", &format!("gui/{uid}")]).arg(&p).status()?;
    if !st.success() {
        bail!("launchctl bootstrap failed");
    }
    println!("installed login item: {}", p.display());
    Ok(())
}

#[cfg(target_os = "macos")]
fn uninstall() -> Result<()> {
    let uid = unsafe { libc::getuid() };
    let _ = std::process::Command::new("launchctl").args(["bootout", &format!("gui/{uid}/{LABEL}")]).output();
    let _ = std::fs::remove_file(plist_path());
    println!("removed login item");
    Ok(())
}

/// Entry point of the desktop app binary (`Namelia.exe` on Windows).
pub fn main_gui() {
    #[cfg(feature = "gui")]
    {
        let launch = crate::gui::Launch::from_args(std::env::args().skip(1));
        if let Err(e) = crate::gui::launch(launch) {
            crate::platform::notify("Namelia", &format!("{e:#}"));
            eprintln!("error: {e:#}");
            std::process::exit(1);
        }
    }
    #[cfg(not(feature = "gui"))]
    main();
}
