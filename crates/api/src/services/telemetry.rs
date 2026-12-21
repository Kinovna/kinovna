//! Logging: JSON on stdout, a level changeable at runtime (setting `logging.level`)
//! and a ring buffer of the latest records for the admin UI.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, reload};

const BUFFER_LINES: usize = 2000;

#[derive(Default)]
pub struct LogBuffer {
    lines: Mutex<VecDeque<String>>,
}

impl LogBuffer {
    fn push(&self, line: String) {
        let mut lines = self.lines.lock().expect("log buffer lock");
        if lines.len() == BUFFER_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    /// The last `limit` records, newest first.
    pub fn recent(&self, limit: usize) -> Vec<serde_json::Value> {
        let lines = self.lines.lock().expect("log buffer lock");
        lines
            .iter()
            .rev()
            .take(limit)
            .map(|l| {
                serde_json::from_str(l).unwrap_or_else(|_| serde_json::Value::String(l.clone()))
            })
            .collect()
    }
}

/// Writing a single event: to stdout and to the buffer.
pub struct TeeWriter {
    buffer: Arc<LogBuffer>,
    line: Vec<u8>,
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.line.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for TeeWriter {
    fn drop(&mut self) {
        let _ = std::io::stdout().lock().write_all(&self.line);
        let text = String::from_utf8_lossy(&self.line).trim_end().to_owned();
        if !text.is_empty() {
            self.buffer.push(text);
        }
    }
}

#[derive(Clone)]
pub struct TeeMakeWriter(Arc<LogBuffer>);

impl<'a> MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            buffer: Arc::clone(&self.0),
            line: Vec::with_capacity(256),
        }
    }
}

type SetFilter = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Runtime logging control.
pub struct Telemetry {
    buffer: Arc<LogBuffer>,
    set_filter: SetFilter,
}

impl Telemetry {
    /// Installs the global subscriber. Called once at startup.
    pub fn init(initial_filter: &str) -> Arc<Self> {
        let filter = EnvFilter::try_new(initial_filter).unwrap_or_else(|_| EnvFilter::new("info"));
        let (filter, handle) = reload::Layer::new(filter);
        let buffer = Arc::new(LogBuffer::default());
        tracing_subscriber::registry()
            .with(filter)
            .with(
                tracing_subscriber::fmt::layer()
                    .json()
                    .with_current_span(true)
                    .with_span_list(false)
                    .with_writer(TeeMakeWriter(Arc::clone(&buffer))),
            )
            .init();
        Arc::new(Self {
            buffer,
            set_filter: Box::new(move |f| {
                let filter = EnvFilter::try_new(f).map_err(|e| e.to_string())?;
                handle.reload(filter).map_err(|e| e.to_string())
            }),
        })
    }

    /// Telemetry without a global subscriber (tests).
    pub fn noop() -> Arc<Self> {
        Arc::new(Self {
            buffer: Arc::default(),
            set_filter: Box::new(|_| Ok(())),
        })
    }

    pub fn set_filter(&self, filter: &str) {
        match (self.set_filter)(filter) {
            Ok(()) => tracing::info!(filter, "log level changed"),
            Err(err) => tracing::warn!(filter, %err, "invalid log filter"),
        }
    }

    pub fn recent(&self, limit: usize) -> Vec<serde_json::Value> {
        self.buffer.recent(limit)
    }

    /// Adds a record (one JSON line) to the buffer without the subscriber (tests with `noop`).
    pub fn record(&self, line: impl Into<String>) {
        self.buffer.push(line.into());
    }
}
