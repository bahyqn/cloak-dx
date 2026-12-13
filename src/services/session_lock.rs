//! Opt-in recovery for Debian/GNOME screen-lock problems.
//!
//! Some desktop sessions leave a running Xray core with broken TUN routes or
//! dead listeners after the screen is locked and unlocked. The user can enable
//! this in Settings → Xray-core → General; the watcher then restarts the core
//! once the session becomes unlocked again. It never touches sing-box and never
//! starts a core that is not already running.

use std::sync::Arc;

use dioxus::prelude::Signal;

#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use dioxus::prelude::WritableExt;

use super::{app_log::AppLog, database::Database, proxy_core::ProxyCoreService};
#[cfg(target_os = "linux")]
use super::{app_log::LogLevel, xray_settings::XraySettings};

#[cfg(target_os = "linux")]
const POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Watches the desktop session lock state and restarts Xray after an unlock.
#[cfg(target_os = "linux")]
pub async fn run_unlock_restarts(
    database: Arc<Database>,
    proxy_core: Arc<ProxyCoreService>,
    logs: AppLog,
    mut data_revision: Signal<u64>,
) {
    // Start from the current state so opening the app while already unlocked
    // does not immediately restart the core.
    let mut was_locked = session_locked().await.unwrap_or(false);
    loop {
        tokio::time::sleep(POLL_INTERVAL).await;
        let Some(locked) = session_locked().await else {
            continue;
        };
        let just_unlocked = was_locked && !locked;
        was_locked = locked;
        if !just_unlocked {
            continue;
        }
        if !XraySettings::load(&database).restart_on_unlock {
            continue;
        }
        let status = proxy_core.status();
        if !status.running || status.engine.as_deref() != Some("xray") {
            continue;
        }
        logs.record(
            LogLevel::Info,
            "Xray",
            "Session unlocked; restarting the Xray core.",
        );
        let core = Arc::clone(&proxy_core);
        let database = Arc::clone(&database);
        let outcome =
            tokio::task::spawn_blocking(move || core.reload_running_subscription(&database)).await;
        match outcome {
            Ok(Ok(Some(status))) => {
                data_revision.with_mut(|revision| *revision += 1);
                match status.warning {
                    Some(warning) => logs.record(LogLevel::Error, "Xray", warning),
                    None => logs.record(
                        LogLevel::Success,
                        "Xray",
                        "Xray core restarted after the screen was unlocked.",
                    ),
                }
            }
            Ok(Ok(None)) => {}
            Ok(Err(error)) => logs.record(
                LogLevel::Error,
                "Xray",
                format!("Could not restart the Xray core after unlock: {error}"),
            ),
            Err(error) => logs.record(
                LogLevel::Error,
                "Xray",
                format!("Could not restart the Xray core after unlock: {error}"),
            ),
        }
    }
}

/// Other platforms do not currently implement the lock-screen recovery.
#[cfg(not(target_os = "linux"))]
pub async fn run_unlock_restarts(
    _database: Arc<Database>,
    _proxy_core: Arc<ProxyCoreService>,
    _logs: AppLog,
    _data_revision: Signal<u64>,
) {
}

/// Whether the current desktop session is locked.
///
/// `loginctl` reports the session's `LockedHint`; when the session id is not
/// exported, GNOME's ScreenSaver D-Bus interface is used instead.
#[cfg(target_os = "linux")]
async fn session_locked() -> Option<bool> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID") {
        let id = id.trim();
        if !id.is_empty() {
            if let Some(locked) = loginctl_locked(id).await {
                return Some(locked);
            }
        }
    }
    gnome_screensaver_active().await
}

#[cfg(target_os = "linux")]
async fn loginctl_locked(session_id: &str) -> Option<bool> {
    let output = tokio::process::Command::new("loginctl")
        .args(["show-session", session_id, "-p", "LockedHint", "--value"])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&output.stdout).trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
async fn gnome_screensaver_active() -> Option<bool> {
    let output = tokio::process::Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.gnome.ScreenSaver",
            "--object-path",
            "/org/gnome/ScreenSaver",
            "--method",
            "org.gnome.ScreenSaver.GetActive",
        ])
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    if text.contains("true") {
        Some(true)
    } else if text.contains("false") {
        Some(false)
    } else {
        None
    }
}
