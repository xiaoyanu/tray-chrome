use super::{MIN_HEIGHT, MIN_WIDTH};
use serde::{Deserialize, Serialize};
use std::{fs, io, os::windows::fs::OpenOptionsExt, path::PathBuf};

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub(super) struct State {
    pub opacity: u8,
    pub clean: bool,
    pub pinned: bool,
    pub bounds: Option<[i32; 4]>,
    pub tabs: Vec<String>,
    pub active: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            opacity: 100,
            clean: false,
            pinned: true,
            bounds: None,
            tabs: Vec::new(),
            active: 0,
        }
    }
}

impl State {
    fn from_json(bytes: &[u8]) -> Self {
        let mut state = serde_json::from_slice::<Self>(bytes).unwrap_or_default();
        if !(1..=100).contains(&state.opacity) {
            state.opacity = 100;
        }
        state.bounds = state.bounds.filter(|[left, top, right, bottom]| {
            (i64::from(MIN_WIDTH)..=16384).contains(&(i64::from(*right) - i64::from(*left)))
                && (i64::from(MIN_HEIGHT)..=16384).contains(&(i64::from(*bottom) - i64::from(*top)))
        });
        for url in &mut state.tabs {
            if !is_session_url(url) {
                *url = "about:blank".into();
            }
        }
        state.active = state.active.min(state.tabs.len().saturating_sub(1));
        state
    }
}

pub(super) fn is_session_url(url: &str) -> bool {
    matches!(url, "about:blank" | super::preferences::BLANK_PAGE) || super::data::is_http_url(url)
}

pub(super) struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            path: directory.join("session.json"),
        }
    }

    pub fn lock(&self) -> io::Result<fs::File> {
        fs::create_dir_all(self.path.parent().expect("session path has a directory"))?;
        fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .share_mode(0)
            .open(self.path.with_extension("lock"))
    }

    pub fn load(&self) -> State {
        fs::read(&self.path).map_or_else(|_| State::default(), |bytes| State::from_json(&bytes))
    }

    pub fn save(&self, state: &State) -> io::Result<()> {
        if let Some(directory) = self.path.parent() {
            fs::create_dir_all(directory)?;
        }
        let payload = serde_json::to_vec_pretty(state)?;
        let temp = self
            .path
            .with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temp, payload)?;
        if let Err(error) = fs::rename(&temp, &self.path) {
            let _ = fs::remove_file(temp);
            return Err(error);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_saved_tabs_and_window_preferences() {
        let store = Store::new(
            std::env::temp_dir().join(format!("traychrome-state-test-{}", std::process::id())),
        );
        let state = State {
            opacity: 53,
            clean: true,
            pinned: true,
            bounds: Some([40, 55, 790, 595]),
            tabs: vec!["https://example.test/".into(), "https://other.test/".into()],
            active: 1,
        };
        store.save(&state).unwrap();
        assert_eq!(store.load(), state);
        store.save(&State::default()).unwrap();
        assert_eq!(store.load(), State::default());
        std::fs::remove_file(store.path).unwrap();
    }

    #[test]
    fn only_one_instance_can_write_a_session() {
        let directory =
            std::env::temp_dir().join(format!("traychrome-lock-test-{}", std::process::id()));
        let store = Store::new(directory.clone());
        let owner = store.lock().unwrap();
        assert!(Store::new(directory.clone()).lock().is_err());
        drop(owner);
        drop(store.lock().unwrap());
        std::fs::remove_file(directory.join("session.lock")).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn session_rejects_unrestorable_urls_and_bad_parameters() {
        let state = State::from_json(br#"{"opacity":0,"bounds":[2,3,4,5],"tabs":["https://example.test/","javascript:alert(1)"],"active":90}"#);
        assert_eq!(state.opacity, 100);
        assert_eq!(state.bounds, None);
        assert_eq!(state.tabs, ["https://example.test/", "about:blank"]);
        assert_eq!(state.active, 1);
        assert_eq!(State::from_json(b"invalid"), State::default());
    }

    #[test]
    fn session_defaults_to_pinned_and_preserves_an_explicit_unpin() {
        assert!(State::from_json(b"{}").pinned);
        assert!(!State::from_json(br#"{"pinned":false}"#).pinned);
    }
}
