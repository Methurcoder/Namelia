//! Settings (TOML) and application directories.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// d1-omni-600M (default, fast, ~0.7 GB incl. vision projector)
    Standard,
    /// d1-2B (more accurate, better Japanese, ~1.3 GB)
    Advanced,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NameLang {
    Auto,
    Ja,
    En,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelSpec {
    /// `repo:quant` passed to `llama-server -hf` (downloaded once, then cached locally).
    pub hf: String,
    /// Local GGUF path. Overrides `hf` (use this for a fine-tuned / SFT model).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gguf: Option<PathBuf>,
    /// Local multimodal projector GGUF (needed with `gguf` for image input).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ModelConfig {
    /// llama.cpp server binary (needs >= v1.0.0 for `/v1/systemone`).
    pub llama_server: String,
    pub standard: ModelSpec,
    pub advanced: ModelSpec,
    pub title_standard: ModelSpec,
    pub title_advanced: ModelSpec,
    /// 0 = pick a free port.
    pub port: u16,
    /// Unload the model (kill llama-server) after this many idle seconds -> near-zero RAM when idle.
    pub idle_unload_secs: u64,
    /// Context per parallel slot; also used as the micro-batch (d1 evaluates a whole question in one batch).
    pub ctx_per_slot: u32,
    /// Parallel requests served by llama-server (search reranking fans out over these).
    pub parallel: u32,
    pub gpu_layers: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<u32>,
    /// First start may download the model.
    pub startup_timeout_secs: u64,
    /// Max images sent per request (video frames).
    pub max_images: usize,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            llama_server: "llama-server".into(),
            standard: ModelSpec {
                hf: "LiquidAI/d1-omni-600M-GGUF:Q8_0".into(),
                gguf: None,
                mmproj: None,
                mmproj_url: None,
            },
            advanced: ModelSpec {
                hf: "LiquidAI/d1-2B-GGUF:Q4_K_M".into(),
                gguf: None,
                mmproj: None,
                mmproj_url: None,
            },
            title_standard: ModelSpec {
                hf: "LiquidAI/LFM2.5-VL-450M-GGUF:Q4_K_M".into(),
                gguf: None,
                mmproj: None,
                mmproj_url: Some("https://huggingface.co/LiquidAI/LFM2.5-VL-450M-GGUF/resolve/main/mmproj-LFM2.5-VL-450m-Q8_0.gguf".into()),
            },
            title_advanced: ModelSpec {
                hf: "LiquidAI/LFM3-Omni-2B-GGUF:Q4_K_M".into(),
                gguf: None,
                mmproj: None,
                mmproj_url: Some("https://huggingface.co/LiquidAI/LFM3-Omni-2B-GGUF/resolve/main/mmproj-LFM3-Omni-2B-Q4_K_M.gguf".into()),
            },
            port: 0,
            idle_unload_secs: 90,
            ctx_per_slot: 8192,
            // Windows build runs on the CPU (RAM only) so it works without a large GPU.
            parallel: if cfg!(windows) { 2 } else { 4 },
            gpu_layers: if cfg!(windows) { 0 } else { 99 },
            threads: None,
            startup_timeout_secs: 900,
            max_images: 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Config {
    /// Folders watched for new images / videos.
    pub watch_dirs: Vec<PathBuf>,
    pub recursive: bool,
    /// Automatically rename new files in watched folders.
    pub auto_rename: bool,
    /// Only auto-rename files whose current name looks machine-generated
    /// (Screenshot…, IMG_1234, スクリーンショット…, UUIDs…). Hand-named files are left alone.
    pub rename_only_generic_names: bool,
    /// advanced = d1-2B (default, accurate), standard = d1-omni-600M (fast, light)
    pub mode: Mode,
    /// Generative model for titles, independent of the decision model used for search.
    pub naming_mode: Mode,
    pub name_language: NameLang,
    pub name_max_chars: usize,
    /// Use the capture date where the template asks for it.
    pub date_prefix: bool,
    /// File name template: `{date}` (2026-11-29), `{ymd}` (20261129), `{name}`.
    pub name_template: String,
    /// Joins the words of a name: "_", "-" or " ".
    pub word_separator: String,
    /// Frames extracted from each video for OCR + model analysis.
    pub video_frames: usize,
    /// Detect "extension-only" renames and convert the real file format (originals are backed up).
    pub convert_on_extension_change: bool,
    /// Days to keep original files backed up before conversion.
    pub backup_keep_days: u32,
    /// Keep the raw OCR text in the local DB for lexical pre-filtering at search time.
    pub store_ocr_text: bool,
    /// Candidate budget for the legacy d1 search.
    pub search_rerank_top: usize,
    /// Send thumbnails to the model during search (more accurate, slower).
    pub search_use_images: bool,
    /// Keep a local semantic index alongside file-name and OCR matching.
    pub search_semantic: bool,
    /// Show registered search folders strip in the search UI.
    pub show_search_folders: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_embedding_gguf: Option<PathBuf>,
    /// macOS notifications on rename / conversion failure.
    pub notify: bool,
    /// Record user corrections (restores, manual renames, opened search hits) as SFT data.
    pub collect_feedback: bool,
    pub model: ModelConfig,
}

impl Default for Config {
    fn default() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        Self {
            watch_dirs: default_watch_dirs(&home),
            recursive: false,
            auto_rename: true,
            rename_only_generic_names: true,
            mode: Mode::Advanced,
            naming_mode: Mode::Standard,
            name_language: NameLang::Auto,
            name_max_chars: 60,
            date_prefix: true,
            name_template: "{date}_{name}".into(),
            word_separator: "_".into(),
            video_frames: 6,
            convert_on_extension_change: true,
            backup_keep_days: 30,
            store_ocr_text: true,
            search_rerank_top: 40,
            search_use_images: true,
            search_semantic: true,
            show_search_folders: true,
            search_embedding_gguf: None,
            notify: true,
            collect_feedback: true,
            model: ModelConfig::default(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let p = config_path();
        if !p.exists() {
            let c = Config::default();
            c.save()?;
            return Ok(c);
        }
        let s = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
        let c: Config = toml::from_str(&s).with_context(|| format!("parse {}", p.display()))?;
        Ok(c)
    }

    pub fn save(&self) -> Result<()> {
        let p = config_path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, &p)?;
        Ok(())
    }

    /// Whether names get a date (the setting is on and the template has a date token).
    pub fn wants_date(&self) -> bool {
        self.date_prefix && crate::fsutil::template_has_date(&self.name_template)
    }

    /// Final file stem for a model title.
    pub fn stem_for(&self, date: Option<&str>, title: &str) -> String {
        crate::fsutil::compose_stem(&self.name_template, &self.word_separator, date, title, self.name_max_chars)
    }

    pub fn active_model(&self) -> &ModelSpec {
        match self.mode {
            Mode::Standard => &self.model.standard,
            Mode::Advanced => &self.model.advanced,
        }
    }

    pub fn title_model(&self) -> &ModelSpec {
        match self.naming_mode {
            Mode::Standard => &self.model.title_standard,
            Mode::Advanced => &self.model.title_advanced,
        }
    }

    /// The OCR-role adapter was trained against the official 450M title model.
    pub fn title_adapter(&self) -> Option<PathBuf> {
        if self.naming_mode != Mode::Standard
            || !self.title_model().hf.starts_with("LiquidAI/LFM2.5-VL-450M-GGUF")
        {
            return None;
        }
        let name = "namelia-450m-ocr-role-lora.gguf";
        let local = support_dir().join(name);
        if local.is_file() {
            return Some(local);
        }
        let bin = crate::platform::exe_dir()?;
        let bundled = if cfg!(target_os = "macos") {
            bin.parent()?.join("Resources").join(name)
        } else {
            bin.join(name)
        };
        bundled.is_file().then_some(bundled)
    }

    pub fn audio_title_model_available(&self) -> bool {
        self.naming_mode == Mode::Advanced
            || (self.model.title_advanced.gguf.as_ref().is_some_and(|p| p.is_file())
                && self.model.title_advanced.mmproj.as_ref().is_some_and(|p| p.is_file()))
    }

    pub fn japanese(&self) -> bool {
        match self.name_language {
            NameLang::Ja => true,
            NameLang::En => false,
            NameLang::Auto => system_is_japanese(),
        }
    }

    /// `namelia config set a.b value` — value is parsed as a TOML literal, falling back to a string.
    pub fn set_key(&self, key: &str, raw: &str) -> Result<Config> {
        let mut root = toml::Value::try_from(self)?;
        let val: toml::Value = toml::from_str::<toml::Table>(&format!("v = {raw}"))
            .ok()
            .and_then(|mut t| t.remove("v"))
            .unwrap_or_else(|| toml::Value::String(raw.to_string()));
        let parts: Vec<&str> = key.split('.').collect();
        let mut cur = &mut root;
        for (i, part) in parts.iter().enumerate() {
            let tbl = cur.as_table_mut().context("not a table")?;
            if i == parts.len() - 1 {
                if !tbl.contains_key(*part) && !matches!(*part, "gguf" | "mmproj" | "mmproj_url" | "threads" | "search_embedding_gguf") {
                    bail!("unknown key: {key}");
                }
                tbl.insert(part.to_string(), val.clone());
                break;
            }
            cur = tbl.get_mut(*part).with_context(|| format!("unknown key: {key}"))?;
        }
        let cfg: Config = root.try_into().context("invalid value")?;
        Ok(cfg)
    }
}

fn system_is_japanese() -> bool {
    static JA: OnceLock<bool> = OnceLock::new();
    *JA.get_or_init(crate::platform::system_is_japanese)
}

fn default_watch_dirs(home: &Path) -> Vec<PathBuf> {
    let mut v = vec![
        dirs::desktop_dir().unwrap_or_else(|| home.join("Desktop")),
        dirs::download_dir().unwrap_or_else(|| home.join("Downloads")),
    ];
    if cfg!(windows) {
        // Snipping Tool / Game Bar save here.
        let pics = dirs::picture_dir().unwrap_or_else(|| home.join("Pictures"));
        let vids = dirs::video_dir().unwrap_or_else(|| home.join("Videos"));
        for d in [pics.join("Screenshots"), vids.join("Screen Recordings"), vids.join("Captures")] {
            if d.is_dir() {
                v.push(d);
            }
        }
    }
    v
}

pub fn support_dir() -> PathBuf {
    if let Some(h) = std::env::var_os("NAMELIA_HOME") {
        let d = PathBuf::from(h);
        let _ = std::fs::create_dir_all(&d);
        return d;
    }
    let d = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("Namelia");
    let _ = std::fs::create_dir_all(&d);
    d
}
pub fn config_path() -> PathBuf {
    support_dir().join("config.toml")
}
pub fn db_path() -> PathBuf {
    support_dir().join("namelia.sqlite")
}
pub fn backup_dir() -> PathBuf {
    let d = support_dir().join("backups");
    let _ = std::fs::create_dir_all(&d);
    d
}
/// Unix sockets are limited to ~104 bytes, so the socket lives in the (short) per-user temp dir,
/// keyed by the support dir so separate NAMELIA_HOME instances never collide.
#[cfg(unix)]
pub fn socket_path() -> PathBuf {
    let key = blake3::hash(support_dir().to_string_lossy().as_bytes()).to_hex();
    let uid = unsafe { libc::getuid() };
    std::env::temp_dir().join(format!("namelia-{uid}-{}.sock", &key[..8]))
}
pub fn log_path(name: &str) -> PathBuf {
    let d = support_dir().join("logs");
    let _ = std::fs::create_dir_all(&d);
    d.join(name)
}

pub fn is_under_watch(cfg: &Config, p: &Path) -> bool {
    cfg.watch_dirs.iter().any(|d| {
        if cfg.recursive {
            p.starts_with(d)
        } else {
            p.parent() == Some(d.as_path())
        }
    })
}
