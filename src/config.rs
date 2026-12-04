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
    /// Only profiles created by this version ask for a search model on their first home visit.
    pub search_model_choice_pending: bool,
    /// Folders watched for new images / videos.
    pub watch_dirs: Vec<PathBuf>,
    pub recursive: bool,
    /// Automatically rename new files in watched folders.
    pub auto_rename: bool,
    /// Only auto-rename files whose current name looks machine-generated
    /// (Screenshot…, IMG_1234, スクリーンショット…, UUIDs…). Hand-named files are left alone.
    pub rename_only_generic_names: bool,
    /// standard = d1-omni-600M (default, light), advanced = d1-2B (accurate)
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
    /// Include additional extensions such as .log in regular searches.
    pub search_other_extensions: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_embedding_gguf: Option<PathBuf>,
    /// macOS notifications on rename / conversion failure.
    pub notify: bool,
    /// Record user corrections (restores, manual renames, opened search hits) as SFT data.
    pub collect_feedback: bool,
    pub model: ModelConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SearchMemory {
    Sufficient,
    Limited,
    VeryLimited,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(crate) struct SearchModelSetup {
    pub suggested: Mode,
    pub memory: SearchMemory,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
}

impl SearchModelSetup {
    fn from_memory(total_bytes: Option<u64>, available_bytes: Option<u64>) -> Self {
        const GIB: u64 = 1024 * 1024 * 1024;
        // Budget headroom beyond model residency for the index, image buffers, and the app.
        let memory = if total_bytes.is_some_and(|b| b < 4 * GIB)
            || available_bytes.is_some_and(|b| b < 5 * GIB / 4)
        {
            SearchMemory::VeryLimited
        } else if total_bytes.is_some_and(|b| b < 6 * GIB)
            || available_bytes.is_some_and(|b| b < 5 * GIB / 2)
        {
            SearchMemory::Limited
        } else {
            SearchMemory::Sufficient
        };
        let suggested = if memory == SearchMemory::Sufficient { Mode::Advanced } else { Mode::Standard };
        Self { suggested, memory, total_bytes, available_bytes }
    }
}

impl Default for Config {
    fn default() -> Self {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        Self {
            search_model_choice_pending: false,
            watch_dirs: default_watch_dirs(&home),
            recursive: false,
            auto_rename: true,
            rename_only_generic_names: true,
            mode: Mode::Standard,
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
            search_other_extensions: false,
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
            Self { search_model_choice_pending: true, ..Self::default() }.write_to(&p, false)?;
        }
        let s = std::fs::read_to_string(&p).with_context(|| format!("read {}", p.display()))?;
        let c: Config = toml::from_str(&s).with_context(|| format!("parse {}", p.display()))?;
        Ok(c)
    }

    pub fn save(&self) -> Result<()> {
        self.write_to(&config_path(), true)
    }

    fn write_to(&self, p: &Path, replace: bool) -> Result<()> {
        use std::io::Write;
        let dir = p.parent().context("settings folder unavailable")?;
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(toml::to_string_pretty(self)?.as_bytes())?;
        tmp.as_file().sync_all()?;
        if replace {
            tmp.persist(p)?;
        } else if let Err(error) = tmp.persist_noclobber(p) {
            if error.error.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(error.into());
            }
        }
        Ok(())
    }

    pub(crate) fn search_setup(&self) -> Option<SearchModelSetup> {
        self.search_model_choice_pending.then(|| {
            let (total, available) = crate::platform::physical_memory();
            SearchModelSetup::from_memory(total, available)
        })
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
        adapter_file("namelia-450m-ocr-role-lora.gguf")
    }

    /// The Japanese visual-search adapter was trained against the official d1-omni-600M Q8_0.
    /// It teaches the decision model to read Japanese image questions as it reads English ones.
    pub fn decision_adapter(&self) -> Option<PathBuf> {
        if self.mode != Mode::Standard
            || !self.active_model().hf.starts_with("LiquidAI/d1-omni-600M-GGUF")
            || std::env::var_os("NAMELIA_NO_DECISION_ADAPTER").is_some()
        {
            return None;
        }
        adapter_file("namelia-d1-ja-visual-lora.gguf")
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

/// A model adapter in the support folder, else the one bundled next to the engine.
fn adapter_file(name: &str) -> Option<PathBuf> {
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
    cfg.watch_dirs.iter().any(|dir| {
        if cfg.recursive {
            p.starts_with(dir) || p.ancestors().skip(1).any(|parent| crate::fsutil::same_file(parent, dir))
        } else {
            p.parent().is_some_and(|parent| parent == dir || crate::fsutil::same_file(parent, dir))
        }
    })
}

#[cfg(test)]
mod search_setup_tests {
    use super::*;

    #[test]
    fn an_existing_config_without_the_flag_has_no_first_run_prompt() {
        let config: Config = toml::from_str("mode = \"advanced\"").unwrap();
        assert_eq!(config.mode, Mode::Advanced);
        assert!(config.search_setup().is_none());
    }

    #[test]
    fn memory_recommendation_uses_total_and_available_ram() {
        let mib = 1024_u64 * 1024;
        let setup = |total: u64, free: u64| SearchModelSetup::from_memory(Some(total * mib), Some(free * mib));
        assert_eq!(setup(8_192, 2_560).suggested, Mode::Advanced);
        assert_eq!(setup(8_192, 2_559).memory, SearchMemory::Limited);
        assert_eq!(setup(8_192, 1_279).memory, SearchMemory::VeryLimited);
        assert_eq!(setup(4_096, 3_072).suggested, Mode::Standard);
        assert_eq!(setup(3_072, 3_072).memory, SearchMemory::VeryLimited);
    }
}
