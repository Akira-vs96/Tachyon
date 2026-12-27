use std::time::Duration;

use tauri::{AppHandle, Emitter};

/// Optional background clipboard watcher that emits `clipboard-detected` when a URL or magnet link
/// is copied. Gracefully exits/no-ops on headless sessions where clipboard access is unavailable.
pub fn spawn_clipboard_watcher(app: AppHandle) {
    tokio::spawn(async move {
        let mut last_seen = String::new();
        let mut interval = tokio::time::interval(Duration::from_secs(2));
        loop {
            interval.tick().await;
            let text = match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                Ok(t) => t,
                Err(_) => continue,
            };
            let trimmed = text.trim();
            if trimmed.is_empty() || trimmed == last_seen {
                continue;
            }
            let is_supported = trimmed.starts_with("http://")
                || trimmed.starts_with("https://")
                || trimmed.starts_with("magnet:?");
            if is_supported && trimmed.len() < 2048 {
                last_seen = trimmed.to_string();
                let _ = app.emit("clipboard-detected", trimmed.to_string());
            }
        }
    });
}
