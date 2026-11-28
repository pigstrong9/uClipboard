//! Watches the WebView2 stack and recovers the app when it breaks.
//!
//! The WebView2 browser process behind every webview (main window, transfers,
//! screenshot overlays) can die underneath the app: a forced kill by an antivirus,
//! a runtime auto-update, or a sleep/wake cycle. Existing webviews cannot come back,
//! and new ones may keep failing for the rest of the process. This module detects
//! that state early and restarts the process, which is lossless for the user:
//! history and settings are persisted.
//!
//! Detection runs on three tracks:
//!
//! 1. A hidden 1x1 probe window created shortly after startup. Its webview child is
//!    checked on every tick, so a dead browser process is noticed within a minute.
//! 2. On every tick, a wall-clock jump marks a sleep/wake; every 30 minutes a
//!    periodic check fires. Both destroy and rebuild the probe window on a side
//!    thread: a hung browser makes controller creation never complete, which the
//!    timeout turns into the same recovery path. This replaces `RunEvent::Resumed`,
//!    which the Windows event loop never emits.
//! 3. Screenshot overlay builds report `RPC_E_DISCONNECTED`-shaped failures and
//!    trigger the same recovery instead of surfacing a toast the user may miss.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

/// Label of the hidden probe window.
const PROBE_LABEL: &str = "webview-probe";
/// Temp-file marker written before an automatic restart; the restarted process
/// consumes it once to learn that a restart already happened in its chain. A
/// file instead of an environment variable because writing the process
/// environment from a multi-threaded program is no longer sound in Rust
/// (unsafe since edition 2024) and this process shares its threads with
/// WebView2 FFI.
const MARKER_SUFFIX: &str = "-webview-restart.marker";
/// A marker older than this is stale (the restart never happened or the user
/// launched manually afterwards) and is ignored.
const MARKER_FRESH: Duration = Duration::from_secs(10 * 60);
/// Seconds between checks. The probe rebuild fires every 30 minutes.
const TICK_SECS: u64 = 60;
/// Seconds before the first probe window is created, so startup finishes first.
const START_DELAY_SECS: u64 = 15;
/// Active probe rebuild period.
const PROBE_PERIOD_SECS: u64 = 30 * 60;
/// A wall-clock jump of this size between ticks is treated as a sleep/wake.
const WAKE_JUMP_SECS: u64 = 120;
/// How long a probe rebuild may take before the stack counts as hung.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// Delay before retrying a failed screenshot window build once.
pub const BUILD_RETRY_DELAY: Duration = Duration::from_millis(300);

/// Environment overrides for the probe schedule, useful when diagnosing on a
/// machine where the failure only shows up in the field. Values are in seconds.
fn env_secs(var: &str, default: u64) -> u64 {
    std::env::var(var)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default)
        .clamp(1, 3600)
}

pub fn spawn_monitor(app: AppHandle) {
    std::thread::spawn(move || monitor_loop(app));
}

fn monitor_loop(app: AppHandle) {
    let tick = Duration::from_secs(env_secs("UCLIPBOARD_PROBE_TICK_SECS", TICK_SECS));
    std::thread::sleep(Duration::from_secs(env_secs(
        "UCLIPBOARD_PROBE_START_SECS",
        START_DELAY_SECS,
    )));
    let mut probe_active = create_probe(&app).is_ok();
    if !probe_active {
        log::warn!("webview probe window not created; relying on periodic probes only");
    }
    let mut last_wall = SystemTime::now();
    let mut ticks: u64 = 0;
    let period_ticks = (PROBE_PERIOD_SECS / tick.as_secs().max(1)).max(1);
    loop {
        std::thread::sleep(tick);
        ticks += 1;
        let now = SystemTime::now();
        // SystemTime jumps forward across sleep and can move backwards on manual
        // clock changes; both are reasons to distrust the webview stack and probe it.
        let jumped = now
            .duration_since(last_wall)
            .map(|delta| delta.as_secs() >= WAKE_JUMP_SECS)
            .unwrap_or(true);
        last_wall = now;

        // The browser process backing the probe (and every existing webview with
        // it) is gone; the main window cannot come back on its own.
        if probe_active && !probe_webview_alive(&app) {
            recover(&app, "webview browser process exited");
            // Recover either restarted the process (never returning) or asked the
            // user for a manual restart; either way there is nothing left to watch.
            log::warn!("webview probe monitor stopping after unresolvable failure");
            break;
        }
        if jumped || ticks.is_multiple_of(period_ticks) {
            // Rebuild the probe so a hung browser (controller creation never
            // completes) or a runtime that can no longer start one is caught here
            // instead of at the moment the user presses the screenshot hotkey.
            if let Err(error) = rebuild_probe(&app) {
                recover(&app, &format!("webview probe failed: {error}"));
                log::warn!("webview probe monitor stopping after unresolvable failure");
                break;
            } else {
                probe_active = true;
            }
        }
    }
}

fn create_probe(app: &AppHandle) -> Result<(), String> {
    WebviewWindowBuilder::new(
        app,
        PROBE_LABEL,
        WebviewUrl::External("about:blank".parse().expect("valid url")),
    )
    .inner_size(1.0, 1.0)
    .decorations(false)
    .resizable(false)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .build()
    .map(|_| ())
    .map_err(|error| error.to_string())
}

/// Destroys the current probe and rebuilds it on a side thread, so a hung
/// controller creation cannot block the monitor thread forever.
fn rebuild_probe(app: &AppHandle) -> Result<(), String> {
    destroy_probe(app);
    match attempt_probe(app) {
        Ok(()) => Ok(()),
        Err(error) => {
            // The label may still be held by a window that has not finished
            // closing; make sure it is gone and try once more before failing.
            destroy_probe(app);
            attempt_probe(app).map_err(|retry| format!("{error}; retry: {retry}"))
        }
    }
}

fn destroy_probe(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(PROBE_LABEL) {
        let _ = window.destroy();
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn attempt_probe(app: &AppHandle) -> Result<(), String> {
    let handle = app.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(create_probe(&handle));
    });
    // A timed-out attempt leaves its thread parked in the never-completing build
    // while holding an AppHandle. That only happens when the stack is hung; the
    // recovery that follows restarts (or abandons) the process either way, so the
    // leak stays bounded to the already-unrecoverable state.
    rx.recv_timeout(PROBE_TIMEOUT)
        .unwrap_or_else(|_| Err("probe rebuild timed out".to_string()))
}

/// True when the probe window still has a live webview child, which is what dies
/// together with the browser process.
///
/// Verified against the locked dependencies (wry 0.57.3): the `Chrome_WidgetWin_1`
/// children are created by the browser process, so a forced kill of that process
/// destroys all of them within seconds (0/2 alive in the survivability test),
/// while
/// the top-level windows stay. A renderer crash is a different failure — the
/// child stays and the page goes blank — which the periodic rebuild cannot see
/// either, but WebView2 respawns renderers on its own.
#[cfg(target_os = "windows")]
fn probe_webview_alive(app: &AppHandle) -> bool {
    app.get_webview_window(PROBE_LABEL)
        .and_then(|window| window.hwnd().ok())
        .map(|hwnd| crate::platform::window_has_webview_child(hwnd.0 as isize))
        .unwrap_or(false)
}

/// Without a window child to check, an existing window is the only signal; the
/// periodic rebuild covers platforms where the webview can die invisibly.
#[cfg(not(target_os = "windows"))]
fn probe_webview_alive(app: &AppHandle) -> bool {
    app.get_webview_window(PROBE_LABEL).is_some()
}

/// Notifies the user and restarts the process. Safe to call from any thread; a
/// second failure in the same restart chain only raises a notice instead of
/// looping forever on a system that is broken beyond a restart.
pub fn recover(app: &AppHandle, reason: &str) {
    log::error!("webview stack is broken ({reason}); starting automatic recovery");
    if restarted_once(app) {
        log::error!("an automatic restart already happened; asking for a manual restart");
        crate::tray::notify(
            app,
            "截图引擎异常，自动重启后仍未恢复，请手动重启 uClipboard",
            "The screenshot engine still fails after a restart. Please restart uClipboard manually",
        );
        return;
    }
    mark_restarted(app);
    crate::tray::notify(
        app,
        "截图引擎异常，uClipboard 正在自动重启以恢复",
        "The screenshot engine failed; uClipboard is restarting to recover",
    );
    app.restart();
}

/// Marker file keyed by the app identifier, so parallel instances (a real install
/// and a verification build) cannot read each other's restart state.
fn marker_path(app: &AppHandle) -> PathBuf {
    std::env::temp_dir().join(format!("{}{MARKER_SUFFIX}", app.config().identifier))
}

/// True once per process when this process only exists because of an automatic
/// restart. The marker file is consumed on the first read, so a later manual
/// launch never inherits it; stale files past the freshness window are ignored.
fn restarted_once(app: &AppHandle) -> bool {
    static RESTARTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *RESTARTED.get_or_init(|| {
        let path = marker_path(app);
        let fresh = std::fs::read(&path)
            .ok()
            .and_then(|bytes| {
                let written = String::from_utf8(bytes).ok()?.trim().parse::<u64>().ok()?;
                let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
                Some(now.saturating_sub(written) < MARKER_FRESH.as_secs())
            })
            .unwrap_or(false);
        let _ = std::fs::remove_file(&path);
        fresh
    })
}

fn mark_restarted(app: &AppHandle) {
    let written = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|delta| delta.as_secs())
        .unwrap_or_default();
    let _ = std::fs::write(marker_path(app), written.to_string());
}

/// Matches the WebView2 errors that mean "the browser process behind the
/// environment is gone". The exact text depends on the wry/webview2-com Display
/// chain and the OS locale, so match loosely on the well-known signatures.
pub fn is_disconnect_error(error: &str) -> bool {
    let lower = error.to_ascii_lowercase();
    lower.contains("80010108")
        || lower.contains("rpc_e_disconnected")
        || lower.contains("disconnected from its clients")
        || lower.contains("断开")
}

#[cfg(test)]
mod tests {
    use super::is_disconnect_error;

    #[test]
    fn matches_disconnect_signatures() {
        assert!(is_disconnect_error(
            "failed to create webview: 0x80010108 The object invoked has disconnected from its clients"
        ));
        assert!(is_disconnect_error("RPC_E_DISCONNECTED (0x80010108)"));
        assert!(is_disconnect_error("对象已与其客户端断开连接。"));
        assert!(is_disconnect_error(
            "WebView2Error(WindowsError(Error { code: HRESULT(0x80010108) }))"
        ));
    }

    #[test]
    fn ignores_other_errors() {
        assert!(!is_disconnect_error(""));
        assert!(!is_disconnect_error(
            "a webview window with the label `screenshot-x` already exists"
        ));
        assert!(!is_disconnect_error("network request timed out"));
        assert!(!is_disconnect_error("0x8007000e out of memory"));
    }
}
