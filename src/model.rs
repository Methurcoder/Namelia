//! d1 decision-model runtime: a lazily started, idle-unloaded `llama-server` sidecar
//! speaking the `/v1/systemone` API (choice / score / noul answers, zero output tokens).
use crate::config::{log_path, support_dir, Config};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Map, Value};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::Mutex;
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
}

pub struct ModelManager {
    server: Mutex<Option<Server>>,
    last_used: Mutex<Instant>,
    agent: ureq::Agent,
}

impl Default for ModelManager {
    fn default() -> Self {
        Self::new()
    }
}

fn pid_file() -> std::path::PathBuf {
    support_dir().join("llama-server.pid")
}

fn kill_stale() {
    if let Ok(s) = std::fs::read_to_string(pid_file()) {
        if let Ok(pid) = s.trim().parse::<u32>() {
            if crate::platform::process_name(pid).is_some_and(|n| n.contains("llama-server")) {
                crate::platform::terminate(pid);
            }
        }
        let _ = std::fs::remove_file(pid_file());
    }
}

/// The llama-server binary: an explicit path, one bundled next to the app (Windows zip:
/// `llama\llama-server.exe`), PATH, or Homebrew's location (GUI apps get a minimal PATH).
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

fn log_tail() -> String {
    let s = std::fs::read_to_string(log_path("llama-server.log")).unwrap_or_default();
    let lines: Vec<&str> = s.lines().collect();
    lines[lines.len().saturating_sub(15)..].join("\n")
}

impl ModelManager {
    pub fn new() -> Self {
        Self {
            server: Mutex::new(None),
            last_used: Mutex::new(Instant::now()),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(5))
                .timeout(Duration::from_secs(300))
                .build(),
        }
    }

    fn key(cfg: &Config) -> String {
        let m = cfg.active_model();
        format!("{:?}|{}|{:?}|{:?}|{}|{}", cfg.mode, m.hf, m.gguf, m.mmproj, cfg.model.ctx_per_slot, cfg.model.parallel)
    }

    pub fn is_loaded(&self) -> bool {
        self.server.lock().unwrap().is_some()
    }

    /// Start (or reuse) llama-server for the active mode; returns its port.
    fn ensure(&self, cfg: &Config) -> Result<u16> {
        let mut guard = self.server.lock().unwrap();
        let key = Self::key(cfg);
        if let Some(s) = guard.as_mut() {
            if s.key == key && matches!(s.child.try_wait(), Ok(None)) {
                return Ok(s.port);
            }
            let _ = s.child.kill();
            let _ = s.child.wait();
            *guard = None;
        }
        kill_stale();
        let port = if cfg.model.port != 0 { cfg.model.port } else { free_port()? };
        let spec = cfg.active_model();
        let slots = cfg.model.parallel.max(1);
        let ctx = cfg.model.ctx_per_slot.max(2048);
        let mut cmd = crate::platform::command(llama_server_path(cfg));
        cmd.args(["--host", "127.0.0.1", "--port", &port.to_string()]);
        match &spec.gguf {
            Some(g) => {
                cmd.arg("-m").arg(g);
                if let Some(mm) = &spec.mmproj {
                    cmd.arg("--mmproj").arg(mm);
                }
            }
            None => {
                cmd.args(["-hf", &spec.hf]);
            }
        }
        cmd.args([
            "-c",
            &(ctx * slots).to_string(),
            "-np",
            &slots.to_string(),
            "-b",
            &ctx.to_string(),
            "-ub",
            &ctx.to_string(),
            "-ngl",
            &cfg.model.gpu_layers.to_string(),
        ]);
        if let Some(t) = cfg.model.threads {
            cmd.args(["-t", &t.to_string()]);
        }
        let log = std::fs::File::create(log_path("llama-server.log"))?;
        cmd.stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log);
        let mut child = cmd.spawn().with_context(|| {
            format!(
                "could not start `{}` — {}",
                llama_server_path(cfg).display(),
                if cfg!(windows) { "reinstall Namelia (llama\\llama-server.exe is missing)" } else { "install llama.cpp >= v1.0.0 (`brew install llama.cpp`)" }
            )
        })?;
        let _ = std::fs::write(pid_file(), child.id().to_string());

        // Wait for health (the first run downloads the GGUF + mmproj).
        let deadline = Instant::now() + Duration::from_secs(cfg.model.startup_timeout_secs);
        let health = format!("http://127.0.0.1:{port}/health");
        loop {
            if let Ok(Some(st)) = child.try_wait() {
                bail!("llama-server exited ({st}).\n{}", log_tail());
            }
            if let Ok(r) = self.agent.get(&health).timeout(Duration::from_secs(2)).call() {
                if r.status() == 200 {
                    break;
                }
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                bail!("llama-server did not become ready in time.\n{}", log_tail());
            }
            std::thread::sleep(Duration::from_millis(200));
        }

        // Make sure this llama.cpp actually serves native decision models.
        let models: Value = self
            .agent
            .get(&format!("http://127.0.0.1:{port}/v1/models"))
            .call()
            .map_err(|e| anyhow!("{e}"))?
            .into_json()?;
        let decisions = models["data"]
            .as_array()
            .map(|a| {
                a.iter().any(|m| {
                    m["architecture"]["output_modalities"]
                        .as_array()
                        .map(|o| o.iter().any(|x| x == "decisions"))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        if !decisions {
            let _ = child.kill();
            let _ = child.wait();
            bail!(
                "this llama-server does not support /v1/systemone (d1 decision models).\n\
                 Upgrade llama.cpp to >= v1.0.0:  brew upgrade llama.cpp"
            );
        }
        *guard = Some(Server { child, port, key });
        *self.last_used.lock().unwrap() = Instant::now();
        Ok(port)
    }

    /// Warm up / download the model.
    pub fn warm(&self, cfg: &Config) -> Result<()> {
        self.ensure(cfg).map(|_| ())
    }

    pub fn systemone(&self, cfg: &Config, body: &Value) -> Result<Answers> {
        let port = self.ensure(cfg)?;
        *self.last_used.lock().unwrap() = Instant::now();
        let url = format!("http://127.0.0.1:{port}/v1/systemone");
        let res = self.agent.post(&url).send_json(body.clone());
        *self.last_used.lock().unwrap() = Instant::now();
        match res {
            Ok(r) => Ok(Answers(r.into_json()?)),
            Err(ureq::Error::Status(code, r)) => {
                bail!("model error {code}: {}", r.into_string().unwrap_or_default())
            }
            Err(e) => Err(anyhow!("model request failed: {e}")),
        }
    }

    /// Kill the server after `idle_unload_secs` without requests (keeps idle RAM near zero).
    pub fn reap_idle(&self, cfg: &Config) {
        let idle = self.last_used.lock().unwrap().elapsed();
        if idle < Duration::from_secs(cfg.model.idle_unload_secs) {
            return;
        }
        self.shutdown();
    }

    pub fn shutdown(&self) {
        if let Some(mut s) = self.server.lock().unwrap().take() {
            #[cfg(unix)]
            crate::platform::terminate(s.child.id());
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(3) {
                if let Ok(Some(_)) = s.child.try_wait() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = s.child.kill();
            let _ = s.child.wait();
            let _ = std::fs::remove_file(pid_file());
        }
    }
}

impl Drop for ModelManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}
