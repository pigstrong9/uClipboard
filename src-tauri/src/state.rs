use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::settings::Settings;
use crate::storage::Store;

/// Remembers the clipboard write we just performed so the monitor can ignore it.
///
/// The old implementation skipped the next change unconditionally for a fixed window,
/// which also discarded a real copy made right after a paste. Matching the write itself
/// (payload hash, plus the clipboard sequence on Windows) keeps that from happening.
#[derive(Debug, Default)]
pub struct Suppression {
    until: Option<Instant>,
    hash: Option<String>,
    /// Image round-trips can be re-encoded by the OS, so the payload hash may differ on
    /// platforms without a usable change counter. The short time window covers that case.
    allow_mismatch: bool,
    #[cfg(target_os = "windows")]
    sequence: Option<u32>,
}

impl Suppression {
    pub fn arm(&mut self, window: Duration, hash: Option<String>, allow_mismatch: bool) {
        self.until = Some(Instant::now() + window);
        self.hash = hash;
        self.allow_mismatch = allow_mismatch;
        #[cfg(target_os = "windows")]
        {
            // Captured after the write, so it identifies the revision we produced.
            self.sequence = crate::platform::clipboard_sequence();
        }
    }

    /// Returns true when `(sequence, hash)` is the write armed above, not a new copy.
    pub fn should_skip(&mut self, sequence: Option<u32>, hash: &str, is_image: bool) -> bool {
        #[cfg(not(target_os = "windows"))]
        let _ = sequence;
        let Some(until) = self.until else {
            return false;
        };
        if Instant::now() > until {
            self.reset();
            return false;
        }
        // The clipboard sequence identifies the exact revision we wrote: the same
        // sequence is our content (even when the format was re-encoded), a different
        // one is a real copy made in the meantime. This check runs before the hash
        // match so a real copy of the same payload is not discarded.
        #[cfg(target_os = "windows")]
        if let Some(expected) = self.sequence {
            self.reset();
            return sequence == Some(expected);
        }
        if self.hash.as_deref() == Some(hash) {
            self.reset();
            return true;
        }
        // Image round-trips can be re-encoded by the OS, so the payload hash may differ
        // on platforms without a usable change counter. Only a mismatching image is
        // treated as that round-trip; any other kind is a real copy.
        if self.allow_mismatch && is_image {
            self.reset();
            return true;
        }
        // Nothing identifies this content as our write, so record it normally.
        self.reset();
        false
    }

    fn reset(&mut self) {
        self.until = None;
        self.hash = None;
        self.allow_mismatch = false;
        #[cfg(target_os = "windows")]
        {
            self.sequence = None;
        }
    }
}

pub struct AppState {
    pub store: Arc<Mutex<Store>>,
    pub settings: Arc<Mutex<Settings>>,
    pub config_path: PathBuf,
    pub suppress: Arc<Mutex<Suppression>>,
    pub media_dir: PathBuf,
    pub transfer_ids: Mutex<Vec<String>>,
    pub target_hwnd: Mutex<Option<isize>>,
    pub screenshot: Mutex<Option<crate::screenshot::ScreenshotSession>>,
    pub main_shown_at: Mutex<Option<std::time::Instant>>,
}

/// The subset of [`AppState`] that commands hand to blocking tasks. `State<'_, AppState>`
/// is borrowed, so anything wanting to run on a `spawn_blocking` thread clones this instead.
#[derive(Clone)]
pub struct SharedState {
    pub store: Arc<Mutex<Store>>,
    pub settings: Arc<Mutex<Settings>>,
    pub suppress: Arc<Mutex<Suppression>>,
    pub media_dir: PathBuf,
}

impl AppState {
    pub fn shared(&self) -> SharedState {
        SharedState {
            store: Arc::clone(&self.store),
            settings: Arc::clone(&self.settings),
            suppress: Arc::clone(&self.suppress),
            media_dir: self.media_dir.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn armed_for(hash: &str, allow_mismatch: bool, sequence: Option<u32>) -> Suppression {
        #[cfg(not(target_os = "windows"))]
        let _ = sequence;
        Suppression {
            until: Some(Instant::now() + Duration::from_secs(5)),
            hash: Some(hash.to_string()),
            allow_mismatch,
            #[cfg(target_os = "windows")]
            sequence,
        }
    }

    #[test]
    fn skips_only_the_armed_payload() {
        let mut suppression = armed_for("ours", false, None);
        assert!(suppression.should_skip(None, "ours", false));

        let mut suppression = armed_for("ours", false, None);
        assert!(!suppression.should_skip(None, "a real copy", false));
    }

    #[test]
    fn image_mismatch_skips_only_another_image() {
        let mut suppression = armed_for("ours", true, None);
        assert!(suppression.should_skip(None, "re-encoded", true));

        let mut suppression = armed_for("ours", true, None);
        assert!(!suppression.should_skip(None, "someone else's text", false));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_new_sequence_is_a_real_copy_even_with_the_same_hash() {
        let mut suppression = armed_for("ours", false, Some(7));
        assert!(suppression.should_skip(Some(7), "re-encoded", true));

        let mut suppression = armed_for("ours", false, Some(7));
        assert!(!suppression.should_skip(Some(8), "ours", false));
    }

    #[test]
    fn expires_after_the_window() {
        let mut suppression = Suppression::default();
        suppression.arm(Duration::ZERO, Some("ours".to_string()), false);
        std::thread::sleep(Duration::from_millis(2));
        assert!(!suppression.should_skip(None, "ours", false));
    }
}
