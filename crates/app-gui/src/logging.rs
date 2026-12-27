use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::Utc;
use core_state::AppConfig;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::EnvFilter;

pub fn append_log_line(log_path: &Path, level: &str, message: &str) {
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
        let ts = Utc::now().to_rfc3339();
        let _ = writeln!(file, "[{ts}] [{level}] {message}");
        let _ = file.flush();
    }
}

#[derive(Clone)]
struct TeeMakeWriter {
    file: Option<Arc<Mutex<File>>>,
}

struct TeeWriter {
    file: Option<Arc<Mutex<File>>>,
    stderr: io::Stderr,
}

impl<'a> MakeWriter<'a> for TeeMakeWriter {
    type Writer = TeeWriter;

    fn make_writer(&'a self) -> Self::Writer {
        TeeWriter {
            file: self.file.clone(),
            stderr: io::stderr(),
        }
    }
}

impl Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(shared) = &self.file {
            if let Ok(mut f) = shared.lock() {
                let _ = f.write_all(buf);
            }
        }
        let _ = self.stderr.write_all(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(shared) = &self.file {
            if let Ok(mut f) = shared.lock() {
                let _ = f.flush();
            }
        }
        let _ = self.stderr.flush();
        Ok(())
    }
}

pub fn init_logging() -> PathBuf {
    let data_dir = AppConfig::default_data_dir();
    let staging_dir = AppConfig::default_staging_dir();
    let log_path = AppConfig::default_log_path();

    let _ = fs::create_dir_all(&data_dir);
    let _ = fs::create_dir_all(&staging_dir);

    let panic_log_path = log_path.clone();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let thread_name = thread.name().unwrap_or("unnamed");
        let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
            (*s).to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_string()
        };
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());
        let backtrace = std::backtrace::Backtrace::force_capture();
        let report = format!(
            "thread '{thread_name}' panicked at {location}: {payload}\nbacktrace:\n{backtrace}"
        );
        append_log_line(&panic_log_path, "PANIC", &report);
        eprintln!("Tachyon panic: {report}");
    }));

    let opened_file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .ok()
        .map(|f| Arc::new(Mutex::new(f)));

    let make_writer = TeeMakeWriter { file: opened_file };
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_ansi(false)
        .with_target(true)
        .with_writer(make_writer)
        .try_init();

    let exe_path = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| format!("unavailable ({e})"));
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| format!("unavailable ({e})"));
    let config_path = AppConfig::default_config_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| format!("unavailable ({e})"));
    let db_path = AppConfig::default_db_path()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|e| format!("unavailable ({e})"));

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        current_exe = %exe_path,
        current_dir = %cwd,
        data_dir = %data_dir.display(),
        config_path = %config_path,
        db_path = %db_path,
        staging_dir = %staging_dir.display(),
        log_path = %log_path.display(),
        "Starting Tachyon GUI"
    );

    log_path
}
