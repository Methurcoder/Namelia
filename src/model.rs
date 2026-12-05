//! d1 decision-model runtime: a lazily started, idle-unloaded `llama-server` sidecar
//! speaking the `/v1/systemone` API (choice / score / noul answers, zero output tokens).
use crate::config::{log_path, support_dir, Config, ModelSpec};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Map, Value};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- questions

pub enum Q {
    /// yes/no -> P(yes)
    Noul(String),
    /// pick one option; (label, optional description)
    Choice(String, Vec<(String, Option<String>)>),
    /// ordinal levels, lowest first (2..=10)
    #[allow(dead_code)]
    Score(String, Vec<String>),
}

pub fn request(state: Value, files: &[String], qs: Vec<(String, Q)>) -> Value {
    let mut questions = Map::new();
    for (id, q) in qs {
        let v = match q {
            Q::Noul(i) => json!({"type": "noul", "instructions": i}),
            Q::Choice(i, opts) => {
                let mut c = Map::new();
                for (k, d) in opts {
                    c.insert(k, d.map(Value::String).unwrap_or(Value::Null));
                }
                json!({"type": "choice", "instructions": i, "criteria": c})
            }
            Q::Score(i, levels) => json!({"type": "score", "instructions": i, "criteria": levels}),
        };
        questions.insert(id, v);
    }
    let mut body = json!({"state": state, "questions": questions});
    if !files.is_empty() {
        body["files"] = json!(files);
    }
    body
}

pub struct Answers(pub Value);

impl Answers {
    fn a(&self, id: &str) -> Option<&Value> {
        self.0.get("answers")?.get(id)
    }
    pub fn noul(&self, id: &str) -> Option<f64> {
        self.a(id)?.get("noul")?.as_f64()
    }
    /// (chosen label, its probability, all probabilities)
    pub fn choice(&self, id: &str) -> Option<(String, f64, Vec<(String, f64)>)> {
        let a = self.a(id)?;
        let c = a.get("choice")?.as_str()?.to_string();
        let mut probs: Vec<(String, f64)> = a
            .get("probabilities")?
            .as_object()?
            .iter()
            .filter_map(|(k, v)| v.as_f64().map(|p| (k.clone(), p)))
            .collect();
        probs.sort_by(|x, y| y.1.total_cmp(&x.1));
        let p = probs.iter().find(|(k, _)| *k == c).map(|x| x.1).unwrap_or(0.0);
        Some((c, p, probs))
    }
    /// Expected level normalised to 0..1.
    #[allow(dead_code)]
    pub fn score01(&self, id: &str) -> Option<f64> {
        let a = self.a(id)?;
        let s = a.get("score")?.as_f64()?;
        let n = a
            .get("legend")
            .and_then(|l| l.as_object().map(|o| o.len()).or(l.as_array().map(|a| a.len())))
            .or_else(|| a.get("probabilities").and_then(|p| p.as_object().map(|o| o.len())))
            .unwrap_or(2);
        Some(if n > 1 { s / (n - 1) as f64 } else { s })
    }
}

// ---------------------------------------------------------------- server manager

struct Server {
    child: Child,
    port: u16,
    key: String,
    pid_file: PathBuf,
}

#[derive(Default)]
struct ServerState {
    server: Option<Server>,
    generation: u64,
    closed: bool,
}

pub struct ModelManager {
    server: Mutex<ServerState>,
    // Serialize startups while leaving the child handle available for cancellation.
    startup: Mutex<()>,
    last_used: Mutex<Instant>,
    agent: ureq::Agent,
    purpose: Purpose,
    active: AtomicUsize,
    loaded: AtomicBool,
    loading: AtomicBool,
}

struct ResetLoading<'a>(&'a AtomicBool);

impl Drop for ResetLoading<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Decisions,
    Titles,
    Embeddings,
}

// Pin the tokenizer and weights so cached vectors stay comparable across installs.
pub const SEARCH_EMBEDDING_URL: &str = "https://huggingface.co/janusz-bit/multilingual-e5-small-gguf/resolve/57c0a8f1481a66ca991375e4f87311c9e4bd0cc5/multilingual-e5-small-q8_0.gguf";

impl Purpose {
    fn server_name(self) -> &'static str {
        match self {
            Self::Decisions => "llama-server",
            Self::Titles => "title-server",
            Self::Embeddings => "embedding-server",
        }
    }
}

impl Default for ModelManager {
    fn default() -> Self {
        Self::new()
    }
}

fn kill_stale(pid_file: &Path) {
    if let Ok(s) = std::fs::read_to_string(pid_file) {
        if let Ok(pid) = s.trim().parse::<u32>() {
            if crate::platform::process_name(pid).is_some_and(|n| n.contains("llama-server")) {
                crate::platform::terminate(pid);
            }
        }
        let _ = std::fs::remove_file(pid_file);
    }
}

/// MB of image encodings the decision server keeps between questions (about 0.6 MB per photo with
/// d1-omni-600M). Read by the patched engine (packaging/llama.cpp); other llama.cpp builds ignore it.
const DECISION_IMAGE_CACHE_MB: u32 = 64;

/// Hugging Face hub cache as llama.cpp's `-hf` uses it (common/hf-cache.cpp).
fn hf_cache_dir() -> Option<PathBuf> {
    let vars: [(&str, &[&str]); 5] = [
        ("LLAMA_CACHE", &[]),
        ("HF_HUB_CACHE", &[]),
        ("HUGGINGFACE_HUB_CACHE", &[]),
        ("HF_HOME", &["hub"]),
        ("XDG_CACHE_HOME", &["huggingface", "hub"]),
    ];
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    for (var, sub) in vars.into_iter().chain([(home, &[".cache", "huggingface", "hub"][..])]) {
        if let Some(base) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return Some(sub.iter().fold(PathBuf::from(base), |p, s| p.join(s)));
        }
    }
    dirs::home_dir().map(|h| h.join(".cache").join("huggingface").join("hub"))
}

/// The downloaded weights and projector of `repo:quant` in a hub cache, if both are there.
fn hf_cached_model(cache: &Path, spec: &ModelSpec) -> Option<(PathBuf, PathBuf)> {
    let (repo, quant) = spec.hf.split_once(':')?;
    let repo_dir = cache.join(format!("models--{}", repo.replace('/', "--")));
    let mut snapshots = Vec::new();
    if let Ok(rev) = std::fs::read_to_string(repo_dir.join("refs").join("main")) {
        snapshots.push(repo_dir.join("snapshots").join(rev.trim()));
    }
    if let Ok(entries) = std::fs::read_dir(repo_dir.join("snapshots")) {
        snapshots.extend(entries.flatten().map(|e| e.path()));
    }
    let suffix = format!("-{}.gguf", quant.to_ascii_lowercase());
    snapshots.into_iter().find_map(|dir| {
        let files: Vec<PathBuf> = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).collect();
        let pick = |projector: bool| {
            files.iter().find(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                name.ends_with(&suffix) && name.starts_with("mmproj") == projector && p.is_file()
            }).cloned()
        };
        Some((pick(false)?, pick(true)?))
    })
}

/// The bundled search adapter merged into the d1 weights, made once with the engine's own tools
/// (llama-export-lora, then llama-quantize back to the base quant). Applying the rank-16 adapter costs
/// extra matrix products on every question, about a quarter of a warm visual check on Apple GPUs; the
/// merged weights answer within ~0.01 of it. Returns the merged weights and the projector to pass with
/// them. None (load the adapter with --lora) until the base model is downloaded, for a local model of
/// another quant, or when the tools are not next to the server (official engine builds, a GPU build the
/// user picked on Windows).
fn merged_decision_model(server: &Path, spec: &ModelSpec, adapter: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    use sha2::Digest;
    let (_, quant) = spec.hf.split_once(':')?;
    let (base, projector) = match &spec.gguf {
        Some(gguf) => {
            let name = gguf.file_name()?.to_string_lossy().to_ascii_lowercase();
            if !name.ends_with(&format!("-{}.gguf", quant.to_ascii_lowercase())) {
                return None;
            }
            (gguf.clone(), spec.mmproj.clone())
        }
        None => {
            let (base, projector) = hf_cached_model(&hf_cache_dir()?, spec)?;
            (base, Some(projector))
        }
    };
    let tool = |name: &str| server.with_file_name(if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() });
    let (export, quantize) = (tool("llama-export-lora"), tool("llama-quantize"));
    if !export.is_file() || !quantize.is_file() {
        return None;
    }
    // Named by content, so a new adapter or a new base download makes a new file. Hub files are links to
    // blobs named by their own hash (on Windows without link rights, plain files: then name and size).
    let mut hash = sha2::Sha256::new();
    hash.update(std::fs::read(adapter).ok()?);
    hash.update(std::fs::canonicalize(&base).ok()?.file_name()?.to_string_lossy().as_bytes());
    hash.update(std::fs::metadata(&base).ok()?.len().to_le_bytes());
    let tag: String = hash.finalize()[..6].iter().map(|b| format!("{b:02x}")).collect();
    let dir = support_dir().join("models");
    let out = dir.join(format!("d1-search-merged-{tag}-{quant}.gguf"));
    // Merges of an earlier adapter or base are no longer used. Windows keeps a file a running server still
    // has open, so this runs on every start, not only after a new merge.
    let remove_old = || {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("d1-search-merged-") && entry.path() != out {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    };
    if out.is_file() {
        remove_old();
        return Some((out, projector));
    }
    std::fs::create_dir_all(&dir).ok()?;
    let pid = std::process::id();
    let f16 = dir.join(format!(".d1-search-merged-{tag}-{pid}-f16.part"));
    let part = dir.join(format!(".d1-search-merged-{tag}-{pid}.part"));
    let run = |cmd: &mut std::process::Command| {
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    };
    let made = run(crate::platform::command(&export).arg("-m").arg(&base).arg("--lora").arg(adapter).arg("-o").arg(&f16))
        && run(crate::platform::command(&quantize).arg(&f16).arg(&part).arg(quant))
        && std::fs::rename(&part, &out).is_ok();
    let _ = std::fs::remove_file(&f16);
    let _ = std::fs::remove_file(&part);
    if !made {
        eprintln!("Could not merge the search adapter into {}; loading it separately", base.display());
        return None;
    }
    remove_old();
    Some((out, projector))
}

/// The llama-server binary: an explicit path, one bundled next to the app (Windows zip:
/// `llama\llama-server.exe`; macOS app: `Contents/MacOS/llama/llama-server`), PATH, or Homebrew's location (GUI apps get a minimal PATH).
pub fn llama_server_path(cfg: &Config) -> std::path::PathBuf {
    let configured = std::path::PathBuf::from(&cfg.model.llama_server);
    if configured.is_absolute() {
        return configured;
    }
    let exe = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
    if let Some(dir) = crate::platform::exe_dir() {
        for p in [dir.join("llama").join(exe), dir.join(exe)] {
            if p.is_file() {
                return p;
            }
        }
    }
    if let Some(p) = crate::platform::which(&cfg.model.llama_server) {
        return p;
    }
    for p in ["/opt/homebrew/bin/llama-server", "/usr/local/bin/llama-server"] {
        if Path::new(p).is_file() {
            return p.into();
        }
    }
    configured
}

fn free_port() -> Result<u16> {
    let l = TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}

fn log_tail(log: &Path) -> String {
    let s = std::fs::read_to_string(log).unwrap_or_default();
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(15)..].join("\n")
}

impl ModelManager {
    pub fn new() -> Self {
        Self::with_purpose(Purpose::Decisions)
    }

    pub fn for_titles() -> Self {
        Self::with_purpose(Purpose::Titles)
    }

    pub fn for_embeddings() -> Self {
        Self::with_purpose(Purpose::Embeddings)
    }

    fn with_purpose(purpose: Purpose) -> Self {
        Self {
            purpose,
            active: AtomicUsize::new(0),
            loaded: AtomicBool::new(false),
            loading: AtomicBool::new(false),
            server: Mutex::new(ServerState::default()),
            startup: Mutex::new(()),
            last_used: Mutex::new(Instant::now()),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(5))
                .timeout(Duration::from_secs(300))
                .build(),
        }
    }

    fn pid_file(&self) -> std::path::PathBuf {
        support_dir().join(format!("{}.pid", self.purpose.server_name()))
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded.load(Ordering::Relaxed)
    }

    pub fn is_loading(&self) -> bool {
        self.loading.load(Ordering::Relaxed)
    }

    /// Start (or reuse) llama-server for the active mode; returns its port.
    fn ensure(&self, cfg: &Config) -> Result<u16> {
        let (spec, slots, ctx, requested_port) = match self.purpose {
            Purpose::Titles => {
                let ctx = if cfg.naming_mode == crate::config::Mode::Advanced { 8192 } else { 4096 };
                (Some(cfg.title_model()), 1, ctx, 0)
            }
            Purpose::Decisions => (Some(cfg.active_model()), cfg.model.parallel.max(1), cfg.model.ctx_per_slot.max(2048), cfg.model.port),
            Purpose::Embeddings => (None, 1, 4096, 0),
        };
        let gpu_layers = if self.purpose == Purpose::Embeddings { 0 } else { cfg.model.gpu_layers };
        let adapter = match self.purpose {
            Purpose::Titles => cfg.title_adapter(),
            Purpose::Decisions => cfg.decision_adapter(),
            Purpose::Embeddings => None,
        };
        let key = format!("{spec:?}|{slots}|{ctx}|{requested_port}|{}|{gpu_layers}|{:?}|{:?}|{adapter:?}",
            cfg.model.llama_server, cfg.model.threads, cfg.search_embedding_gguf);
        let generation = self.server.lock().unwrap().generation;
        let _startup = self.startup.lock().unwrap();
        {
            let mut state = self.server.lock().unwrap();
            Self::check_generation(&state, generation)?;
            if let Some(server) = state.server.as_mut() {
                if server.key == key && matches!(server.child.try_wait(), Ok(None)) {
                    *self.last_used.lock().unwrap() = Instant::now();
                    return Ok(server.port);
                }
                self.stop_child(state.server.take(), false);
            }
            self.loading.store(true, Ordering::Relaxed);
        }
        let _reset_loading = ResetLoading(&self.loading);
        let pid_file = self.pid_file();
        let port = if requested_port == 0 { free_port()? } else { requested_port };
        let server_path = llama_server_path(cfg);
        #[cfg(windows)]
        if crate::platform::missing_bundled_vc_runtime(&server_path) {
            bail!("Install Microsoft Visual C++ Redistributable (x64) to use the bundled llama-server: {}",
                crate::platform::VC_RUNTIME_DOWNLOAD);
        }
        // Search with the bundled adapter starts from the adapter merged into the d1 weights when that
        // file can be made; otherwise the adapter is loaded with --lora.
        let merged = match (self.purpose, &adapter, spec) {
            (Purpose::Decisions, Some(adapter), Some(spec)) => merged_decision_model(&server_path, spec, adapter),
            _ => None,
        };
        let mut cmd = crate::platform::command(&server_path);
        cmd.args(["--host", "127.0.0.1", "--port", &port.to_string()]);
        if let Some((model, projector)) = &merged {
            cmd.arg("-m").arg(model);
            if let Some(projector) = projector {
                cmd.arg("--mmproj").arg(projector);
            }
        } else if let Some(spec) = spec {
            if let Some(model) = &spec.gguf {
                cmd.arg("-m").arg(model);
            } else {
                cmd.args(["-hf", &spec.hf]);
            }
            if let Some(projector) = &spec.mmproj {
                cmd.arg("--mmproj").arg(projector);
            } else if spec.gguf.is_none() {
                if let Some(url) = &spec.mmproj_url {
                    cmd.args(["--mmproj-url", url]);
                }
            }
        } else {
            cmd.args(["--embeddings", "--pooling", "mean"]);
            if let Some(path) = &cfg.search_embedding_gguf {
                cmd.arg("-m").arg(path);
            } else {
                cmd.args(["--model-url", SEARCH_EMBEDDING_URL]);
            }
        }
        if self.purpose == Purpose::Titles {
            cmd.args(["--reasoning", "off"]);
        }
        if let Some(adapter) = adapter.as_ref().filter(|_| merged.is_none()) {
            cmd.arg("--lora").arg(adapter);
        }
        if self.purpose == Purpose::Decisions {
            // A repeat search over the same photos then runs only the language model on them.
            cmd.env("MTMD_IMAGE_EMBD_CACHE_MB", DECISION_IMAGE_CACHE_MB.to_string());
        }
        // d1 reads each question bidirectionally, so a whole question must fit in one batch.
        let batch = match (&adapter, self.purpose) {
            (_, Purpose::Decisions | Purpose::Embeddings) => ctx,
            (Some(_), Purpose::Titles) => 512,
            (None, Purpose::Titles) => 4096,
        };
        cmd.args([
            "-c",
            &(ctx * slots).to_string(),
            "-np",
            &slots.to_string(),
            "-b",
            &batch.to_string(),
            "-ub",
            &batch.to_string(),
            "-ngl",
            &gpu_layers.to_string(),
        ]);
        if gpu_layers == 0 {
            cmd.args(["--device", "none", "--no-mmproj-offload", "--no-kv-offload", "--no-op-offload"]);
        }
        if let Some(t) = cfg.model.threads {
            cmd.args(["-t", &t.to_string()]);
        }
        let log_file = log_path(&format!("{}.log", self.purpose.server_name()));
        let log = std::fs::File::create(&log_file)?;
        cmd.stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        {
            let mut state = self.server.lock().unwrap();
            Self::check_generation(&state, generation)?;
            kill_stale(&pid_file);
            let child = cmd.spawn().with_context(|| {
                format!(
                    "could not start `{}` — {}",
                    server_path.display(),
                    if cfg!(windows) { "reinstall Namelia (llama\\llama-server.exe is missing)" } else { "reinstall Namelia (Namelia.app/Contents/MacOS/llama/llama-server is missing), or install llama.cpp >= v1.0.0" }
                )
            })?;
            let _ = std::fs::write(&pid_file, child.id().to_string());
            state.server = Some(Server { child, port, key, pid_file });
        }

        let startup = (|| -> Result<()> {
            let timeout = if self.purpose == Purpose::Embeddings {
                cfg.model.startup_timeout_secs.min(120)
            } else {
                cfg.model.startup_timeout_secs
            };
            let started = Instant::now();
            let health = format!("http://127.0.0.1:{port}/health");
            let mut poll = Duration::from_millis(25);
            loop {
                let status = {
                    let mut state = self.server.lock().unwrap();
                    Self::check_generation(&state, generation)?;
                    state.server.as_mut().context("model server stopped")?.child.try_wait()?
                };
                if let Some(status) = status {
                    bail!("llama-server exited ({status}).\n{}", log_tail(&log_file));
                }
                if self.agent.get(&health).timeout(Duration::from_secs(2)).call().is_ok_and(|r| r.status() == 200) {
                    break;
                }
                if started.elapsed() >= Duration::from_secs(timeout) {
                    bail!("llama-server did not become ready in time.\n{}", log_tail(&log_file));
                }
                std::thread::sleep(poll);
                poll = (poll * 2).min(Duration::from_millis(200));
            }
            if self.purpose == Purpose::Decisions {
                let models: Value = self.agent.get(&format!("http://127.0.0.1:{port}/v1/models"))
                    .timeout(Duration::from_secs(2)).call().map_err(|e| anyhow!("{e}"))?.into_json()?;
                let decisions = models["data"].as_array().into_iter().flatten().any(|m| {
                    m["architecture"]["output_modalities"].as_array().into_iter().flatten().any(|x| x == "decisions")
                });
                if !decisions {
                    bail!("llama-server does not support /v1/systemone (d1 decision models). Use llama.cpp >= v1.0.0.");
                }
            }
            Ok(())
        })();
        let mut state = self.server.lock().unwrap();
        Self::check_generation(&state, generation)?;
        if let Err(error) = startup {
            self.stop_child(state.server.take(), false);
            return Err(error);
        }
        self.loaded.store(true, Ordering::Relaxed);
        *self.last_used.lock().unwrap() = Instant::now();
        Ok(port)
    }

    fn check_generation(state: &ServerState, generation: u64) -> Result<()> {
        if state.closed || state.generation != generation {
            bail!("model startup cancelled");
        }
        Ok(())
    }

    /// Warm up / download the model.
    pub fn warm(&self, cfg: &Config) -> Result<()> {
        self.ensure(cfg).map(|_| ())
    }

    pub fn systemone(&self, cfg: &Config, body: &Value) -> Result<Answers> {
        self.post(cfg, "/v1/systemone", body).map(Answers)
    }

    pub fn generate_title(&self, cfg: &Config, body: &Value) -> Result<String> {
        let response = self.post(cfg, "/v1/chat/completions", body)?;
        let choice = &response["choices"][0];
        if choice["finish_reason"] == "length" {
            bail!("title exceeded the output limit");
        }
        choice["message"]["content"].as_str().map(str::to_owned).context("title model returned no text")
    }

    pub fn embeddings(&self, cfg: &Config, input: &[String]) -> Result<Vec<Vec<f32>>> {
        #[derive(serde::Deserialize)]
        struct Embedding {
            index: usize,
            embedding: Vec<f32>,
        }
        #[derive(serde::Deserialize)]
        struct Response {
            data: Vec<Embedding>,
        }
        let response = self.post(cfg, "/v1/embeddings", &json!({"input": input}))?;
        let mut data: Vec<Embedding> = serde_json::from_value::<Response>(response)?.data;
        data.sort_unstable_by_key(|row| row.index);
        if data.len() != input.len() || data.iter().enumerate().any(|(i, row)| {
            row.index != i || row.embedding.len() != 384 || row.embedding.iter().any(|v| !v.is_finite())
        }) {
            bail!("expected one 384-dimensional E5 vector per input");
        }
        Ok(data.into_iter().map(|row| row.embedding).collect())
    }

    fn post(&self, cfg: &Config, endpoint: &str, body: &Value) -> Result<Value> {
        self.active.fetch_add(1, Ordering::SeqCst);
        let result = (|| -> Result<Value> {
            let port = self.ensure(cfg)?;
            let mut request = self.agent.post(&format!("http://127.0.0.1:{port}{endpoint}"));
            if self.purpose != Purpose::Decisions {
                request = request.timeout(Duration::from_secs(90));
            }
            match request.send_json(body.clone()) {
                Ok(r) => Ok(r.into_json()?),
                Err(ureq::Error::Status(code, r)) => {
                    bail!("model error {code}: {}", r.into_string().unwrap_or_default())
                }
                Err(e) => Err(anyhow!("model request failed: {e}")),
            }
        })();
        *self.last_used.lock().unwrap() = Instant::now();
        self.active.fetch_sub(1, Ordering::SeqCst);
        result
    }

    /// Release an idle server, without waiting for startup or interrupting requests.
    pub fn reap_idle(&self, cfg: &Config) {
        if self.active.load(Ordering::SeqCst) != 0 || self.is_loading() { return; }
        let Ok(mut state) = self.server.try_lock() else { return };
        if self.active.load(Ordering::SeqCst) == 0
            && !self.is_loading()
            && self.last_used.lock().unwrap().elapsed() >= Duration::from_secs(cfg.model.idle_unload_secs)
        {
            self.stop_child(state.server.take(), true);
        }
    }

    pub fn shutdown(&self) {
        self.cancel_server(false);
    }

    pub(crate) fn close(&self) {
        self.cancel_server(true);
    }

    fn cancel_server(&self, close: bool) {
        let mut state = self.server.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        state.closed |= close;
        let graceful = close && self.is_loaded();
        self.stop_child(state.server.take(), graceful);
    }

    fn stop_child(&self, server: Option<Server>, graceful: bool) {
        if let Some(mut server) = server {
            self.loaded.store(false, Ordering::Relaxed);
            #[cfg(unix)]
            if graceful && matches!(server.child.try_wait(), Ok(None)) {
                crate::platform::terminate(server.child.id());
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(3) {
                    if let Ok(Some(_)) = server.child.try_wait() { break; }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            #[cfg(not(unix))]
            let _ = graceful;
            let _ = server.child.kill();
            let _ = server.child.wait();
            let _ = std::fs::remove_file(server.pid_file);
        }
    }
}

impl Drop for ModelManager {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn d1_spec() -> ModelSpec {
        ModelSpec { hf: "LiquidAI/d1-omni-600M-GGUF:Q8_0".into(), gguf: None, mmproj: None, mmproj_url: None }
    }

    #[test]
    fn hub_cache_lookup_finds_weights_and_projector_of_the_requested_quant() {
        let cache = tempfile::tempdir().unwrap();
        let repo = cache.path().join("models--LiquidAI--d1-omni-600M-GGUF");
        let snap = repo.join("snapshots").join("abc123");
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::create_dir_all(repo.join("refs")).unwrap();
        std::fs::write(repo.join("refs").join("main"), "abc123\n").unwrap();
        assert_eq!(hf_cached_model(cache.path(), &d1_spec()), None, "nothing downloaded yet");
        for name in ["d1-omni-600M-Q4_K_M.gguf", "d1-omni-600M-Q8_0.gguf"] {
            std::fs::write(snap.join(name), b"w").unwrap();
        }
        assert_eq!(hf_cached_model(cache.path(), &d1_spec()), None, "projector still missing");
        std::fs::write(snap.join("mmproj-d1-omni-600M-Q8_0.gguf"), b"p").unwrap();
        assert_eq!(
            hf_cached_model(cache.path(), &d1_spec()),
            Some((snap.join("d1-omni-600M-Q8_0.gguf"), snap.join("mmproj-d1-omni-600M-Q8_0.gguf")))
        );
    }

    #[test]
    fn adapter_stays_separate_without_the_merge_tools() {
        let dir = tempfile::tempdir().unwrap();
        let server = dir.path().join("llama-server");
        std::fs::write(&server, b"").unwrap();
        let adapter = dir.path().join("adapter.gguf");
        std::fs::write(&adapter, b"a").unwrap();
        assert_eq!(merged_decision_model(&server, &d1_spec(), &adapter), None);
        // A local model of another quant keeps the adapter separate even with the tools present.
        for tool in ["llama-export-lora", "llama-quantize"] {
            std::fs::write(dir.path().join(tool), b"").unwrap();
        }
        let mut custom = d1_spec();
        custom.gguf = Some(dir.path().join("my-d1-finetune-F16.gguf"));
        std::fs::write(custom.gguf.as_ref().unwrap(), b"w").unwrap();
        assert_eq!(merged_decision_model(&server, &custom, &adapter), None);
    }

    #[test]
    fn startup_child_is_not_idle_reaped_and_shutdown_does_not_wait_for_startup() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("test-server.pid");
        let child = std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let pid = child.id();
        std::fs::write(&pid_file, pid.to_string()).unwrap();
        let manager = ModelManager::new();
        let startup = manager.startup.lock().unwrap();
        manager.loading.store(true, Ordering::Relaxed);
        manager.server.lock().unwrap().server = Some(Server {
            child,
            port: 0,
            key: String::new(),
            pid_file: pid_file.clone(),
        });
        let mut cfg = Config::default();
        cfg.model.idle_unload_secs = 0;
        manager.reap_idle(&cfg);
        assert!(crate::platform::process_alive(pid));

        manager.shutdown();
        assert!(!crate::platform::process_alive(pid));
        assert!(!pid_file.exists());
        assert!(ModelManager::check_generation(&manager.server.lock().unwrap(), 0).is_err());
        drop(startup);
    }
}
