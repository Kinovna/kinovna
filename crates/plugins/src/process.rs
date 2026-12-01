//! Plugin process: start, handshake (`initialize`), bidirectional JSON-RPC over stdin/stdout,
//! stderr logs and restart after a crash (with a pause so a crashing plugin does not flood the server).

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use kinovna_extensions::{ExtError, ExtResult};
use kinovna_plugin_sdk::protocol::{
    ENV_MAGIC, ENV_PROTOCOL, InitializeParams, MAGIC, Message, PROTOCOL_VERSION, PluginInfo,
    RpcError, methods,
};
use kinovna_plugin_sdk::{from_rpc, to_rpc};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, mpsc, oneshot};

use crate::host::HostApi;

/// Start and `initialize`.
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// Shortest pause between restarts after a crash.
const RESTART_BACKOFF: Duration = Duration::from_secs(10);

type Pending = Mutex<HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>>;

struct Running {
    child: Child,
    out: mpsc::UnboundedSender<Message>,
    pending: Arc<Pending>,
    alive: Arc<std::sync::atomic::AtomicBool>,
}

/// A running (or runnable) plugin.
pub struct PluginProcess {
    pub id: String,
    executable: PathBuf,
    data_dir: PathBuf,
    host: Arc<dyn HostApi>,
    running: Mutex<Option<Running>>,
    next_id: AtomicU64,
    last_start: std::sync::Mutex<Option<Instant>>,
    info: std::sync::Mutex<Option<PluginInfo>>,
}

impl PluginProcess {
    pub fn new(
        id: &str,
        executable: PathBuf,
        data_dir: PathBuf,
        host: Arc<dyn HostApi>,
    ) -> Arc<Self> {
        Arc::new(Self {
            id: id.to_owned(),
            executable,
            data_dir,
            host,
            running: Mutex::new(None),
            next_id: AtomicU64::new(1),
            last_start: std::sync::Mutex::new(None),
            info: std::sync::Mutex::new(None),
        })
    }

    /// Description from the last `initialize`.
    pub fn info(&self) -> Option<PluginInfo> {
        self.info.lock().expect("info").clone()
    }

    /// Starts the process and performs the handshake. Returns what the plugin can do.
    pub async fn start(self: &Arc<Self>) -> ExtResult<PluginInfo> {
        let mut guard = self.running.lock().await;
        if let Some(r) = guard.as_ref()
            && r.alive.load(Ordering::Relaxed)
            && let Some(info) = self.info()
        {
            return Ok(info);
        }
        *guard = None;
        drop(guard);
        let info = tokio::time::timeout(START_TIMEOUT, self.spawn())
            .await
            .map_err(|_| {
                ExtError::Unavailable(format!("plugin {} did not start in time", self.id))
            })??;
        if info.id != self.id {
            self.stop().await;
            return Err(ExtError::Invalid(format!(
                "plugin reports id {} but is installed as {}",
                info.id, self.id
            )));
        }
        *self.info.lock().expect("info") = Some(info.clone());
        Ok(info)
    }

    async fn spawn(self: &Arc<Self>) -> ExtResult<PluginInfo> {
        *self.last_start.lock().expect("last start") = Some(Instant::now());
        std::fs::create_dir_all(&self.data_dir)?;
        let mut child = Command::new(&self.executable)
            .env(ENV_MAGIC, MAGIC)
            .env(ENV_PROTOCOL, PROTOCOL_VERSION.to_string())
            .current_dir(&self.data_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| ExtError::Unavailable(format!("cannot start plugin {}: {e}", self.id)))?;
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take().expect("piped stderr");
        let (out, mut out_rx) = mpsc::unbounded_channel::<Message>();
        let pending: Arc<Pending> = Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));

        // write
        let id = self.id.clone();
        tokio::spawn(async move {
            while let Some(msg) = out_rx.recv().await {
                let mut line = serde_json::to_string(&msg).expect("message serializes");
                line.push('\n');
                if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                    tracing::debug!(plugin = id, "plugin stdin closed");
                    break;
                }
            }
        });
        // logs
        let id = self.id.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::info!(plugin = id, "{line}");
            }
        });
        // read: responses to our requests, plugin requests to the host API
        let (me, pending_r, alive_r, out_r) = (
            Arc::clone(self),
            Arc::clone(&pending),
            Arc::clone(&alive),
            out.clone(),
        );
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(msg) = serde_json::from_str::<Message>(&line) else {
                    tracing::warn!(plugin = me.id, "invalid message from plugin");
                    continue;
                };
                if msg.is_request() {
                    let (me, out) = (Arc::clone(&me), out_r.clone());
                    tokio::spawn(async move {
                        let method = msg.method.clone().unwrap_or_default();
                        let result = me
                            .host
                            .handle(&me.id, &method, msg.params.unwrap_or(Value::Null))
                            .await;
                        if let Some(id) = msg.id {
                            let _ = out.send(Message::response(id, result));
                        }
                    });
                } else if let Some(id) = msg.id {
                    let result = match msg.error {
                        Some(e) => Err(e),
                        None => Ok(msg.result.unwrap_or(Value::Null)),
                    };
                    if let Some(tx) = pending_r.lock().await.remove(&id) {
                        let _ = tx.send(result);
                    }
                }
            }
            alive_r.store(false, Ordering::Relaxed);
            // pending requests end with an error
            pending_r.lock().await.clear();
            tracing::warn!(plugin = me.id, "plugin process exited");
        });

        *self.running.lock().await = Some(Running {
            child,
            out,
            pending,
            alive,
        });
        let params = serde_json::to_value(InitializeParams {
            protocol: PROTOCOL_VERSION,
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            data_dir: self.data_dir.to_string_lossy().into_owned(),
        })
        .expect("params serialize");
        let info = self
            .request(methods::INITIALIZE, params, START_TIMEOUT)
            .await?;
        serde_json::from_value::<PluginInfo>(info)
            .map_err(|e| ExtError::Invalid(format!("plugin {} sent invalid info: {e}", self.id)))
    }

    /// Request to the running process (without a restart).
    async fn request(&self, method: &str, params: Value, timeout: Duration) -> ExtResult<Value> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let guard = self.running.lock().await;
            let running = guard
                .as_ref()
                .filter(|r| r.alive.load(Ordering::Relaxed))
                .ok_or_else(|| {
                    ExtError::Unavailable(format!("plugin {} is not running", self.id))
                })?;
            running.pending.lock().await.insert(id, tx);
            running
                .out
                .send(Message::request(id, method, params))
                .map_err(|_| ExtError::Unavailable(format!("plugin {} is not running", self.id)))?;
        }
        match tokio::time::timeout(timeout, rx).await {
            Err(_) => Err(ExtError::Timeout(timeout)),
            Ok(Err(_)) => Err(ExtError::Unavailable(format!("plugin {} stopped", self.id))),
            Ok(Ok(result)) => result.map_err(from_rpc),
        }
    }

    /// Plugin call; a crashed process is started again (at most once per `RESTART_BACKOFF`).
    pub async fn call(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> ExtResult<Value> {
        let alive = self
            .running
            .lock()
            .await
            .as_ref()
            .is_some_and(|r| r.alive.load(Ordering::Relaxed));
        if !alive {
            let recent = self
                .last_start
                .lock()
                .expect("last start")
                .is_some_and(|t| t.elapsed() < RESTART_BACKOFF);
            if recent {
                return Err(ExtError::Unavailable(format!(
                    "plugin {} is restarting",
                    self.id
                )));
            }
            tracing::info!(plugin = self.id, "starting plugin process");
            self.start().await?;
        }
        self.request(method, params, timeout).await
    }

    /// Terminates the process (`shutdown`, then kill).
    pub async fn stop(&self) {
        let _ = self
            .request(methods::SHUTDOWN, Value::Null, Duration::from_secs(2))
            .await;
        if let Some(mut running) = self.running.lock().await.take() {
            match tokio::time::timeout(Duration::from_secs(3), running.child.wait()).await {
                Ok(_) => {}
                Err(_) => {
                    let _ = running.child.kill().await;
                }
            }
        }
    }
}

/// Extension error as a host API response.
pub fn host_error(err: ExtError) -> RpcError {
    to_rpc(&err)
}
