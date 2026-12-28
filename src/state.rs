//! `state.toml`: what the program remembers by itself. Losing it does no harm.

use crate::log;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

const MAX_RECENT: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub maximized: bool,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Session keys, latest first.
    pub recent: Vec<String>,
    /// Groups folded in the session list.
    pub collapsed: Vec<String>,
    pub window: Option<Window>,
}

impl State {
    pub fn load(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else { return Self::default() };
        toml::from_str(&text).unwrap_or_else(|e| {
            log!("state.toml ignored: {e}");
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) {
        let r = toml::to_string(self).map_err(|e| e.to_string()).and_then(|t| crate::config::replace(path, &t));
        if let Err(e) = r {
            log!("state.toml not saved: {e}");
        }
    }

    pub fn used(&mut self, key: &str) {
        self.recent.retain(|k| k != key);
        self.recent.insert(0, key.to_string());
        self.recent.truncate(MAX_RECENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_is_unique_ordered_and_bounded() {
        let mut s = State::default();
        for k in ["a", "b", "c", "a", "d", "e", "f"] {
            s.used(k);
        }
        assert_eq!(s.recent, ["f", "e", "d", "a", "c"]);
    }

    #[test]
    fn round_trip() {
        let mut s = State { collapsed: vec!["组".into()], ..Default::default() };
        s.window = Some(Window { left: -5, top: 1, right: 900, bottom: 700, maximized: true });
        assert_eq!(toml::from_str::<State>(&toml::to_string(&s).unwrap()).unwrap(), s);
        assert_eq!(toml::from_str::<State>("").unwrap(), State::default());
    }
}
