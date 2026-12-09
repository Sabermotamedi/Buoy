//! Ignoring sites, in two ways:
//! - config: `HealthCheck.Ignore` patterns (`*` wildcard) matched against the URL, its host or the
//!   container name, e.g. `*.staging.example.com`, `https://example.com/admin*`, `pgadmin`;
//! - UI: press `i` on a site or a container; saved in `data/ignored.json` and read by the monitor
//!   before every check run.
//!
//! Ignored sites are not checked and never alert. Container stats are still shown.

use crate::config::DomainTarget;
use crate::discovery::{glob, host_of};
use crate::report::write_atomic;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct IgnoreList {
    pub urls: Vec<String>,
    pub containers: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Reason {
    /// `HealthCheck.Ignore` in the config (cannot be changed in the UI).
    Config,
    /// Ignored in the UI (this URL).
    Url,
    /// Ignored in the UI (its container).
    Container,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::Config => "config",
            Reason::Url => "ui",
            Reason::Container => "container",
        }
    }
}

pub fn matches_pattern(pattern: &str, url: &str, container: &str) -> bool {
    let p = pattern.trim();
    !p.is_empty()
        && (glob(p, url)
            || host_of(url).is_some_and(|h| glob(p, &h))
            || (!container.is_empty() && glob(p, container)))
}

pub fn reason(d: &DomainTarget, patterns: &[String], list: &IgnoreList) -> Option<Reason> {
    if patterns
        .iter()
        .any(|p| matches_pattern(p, &d.url, &d.container))
    {
        Some(Reason::Config)
    } else if list.urls.iter().any(|u| u == &d.url) {
        Some(Reason::Url)
    } else if !d.container.is_empty() && list.containers.iter().any(|c| c == &d.container) {
        Some(Reason::Container)
    } else {
        None
    }
}

/// True when every site of this container is ignored by a config pattern on its name.
pub fn container_ignored_by_config(name: &str, patterns: &[String]) -> bool {
    patterns
        .iter()
        .any(|p| !p.trim().is_empty() && glob(p.trim(), name))
}

pub struct IgnoreStore {
    pub path: PathBuf,
}

impl IgnoreStore {
    pub fn new(path: &str) -> Self {
        Self {
            path: crate::report::absolute(path),
        }
    }

    pub fn load(&self) -> IgnoreList {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, list: &IgnoreList) -> anyhow::Result<()> {
        write_atomic(&self.path, &serde_json::to_string_pretty(list)?)
    }

    /// Ignore / un-ignore a URL; returns true when it is now ignored.
    pub fn toggle_url(&self, url: &str) -> anyhow::Result<bool> {
        let mut list = self.load();
        let now = toggle(&mut list.urls, url);
        self.save(&list)?;
        Ok(now)
    }

    /// Ignore / un-ignore all sites of a container; returns true when it is now ignored.
    pub fn toggle_container(&self, name: &str) -> anyhow::Result<bool> {
        let mut list = self.load();
        let now = toggle(&mut list.containers, name);
        self.save(&list)?;
        Ok(now)
    }
}

fn toggle(items: &mut Vec<String>, value: &str) -> bool {
    if let Some(i) = items.iter().position(|v| v == value) {
        items.remove(i);
        false
    } else {
        items.push(value.to_string());
        items.sort();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(url: &str, container: &str) -> DomainTarget {
        DomainTarget {
            url: url.into(),
            container: container.into(),
            ..Default::default()
        }
    }

    #[test]
    fn config_patterns_match_url_host_or_container() {
        let p = vec!["*.staging.example.com".to_string(), "pgadmin".to_string()];
        let none = IgnoreList::default();
        assert_eq!(
            reason(&target("https://a.staging.example.com", ""), &p, &none),
            Some(Reason::Config)
        );
        assert_eq!(
            reason(&target("https://db.example.com", "pgadmin"), &p, &none),
            Some(Reason::Config)
        );
        assert_eq!(
            reason(&target("https://example.com", "web"), &p, &none),
            None
        );
        assert!(matches_pattern(
            "https://example.com/admin*",
            "https://example.com/admin/login",
            ""
        ));
    }

    #[test]
    fn ui_list_by_url_or_container() {
        let list = IgnoreList {
            urls: vec!["https://a.example.com".into()],
            containers: vec!["legacy".into()],
        };
        assert_eq!(
            reason(&target("https://a.example.com", "web"), &[], &list),
            Some(Reason::Url)
        );
        assert_eq!(
            reason(&target("https://old.example.com", "legacy"), &[], &list),
            Some(Reason::Container)
        );
        assert_eq!(
            reason(&target("https://b.example.com", "web"), &[], &list),
            None
        );
    }

    #[test]
    fn store_toggles_and_persists() {
        let dir = std::env::temp_dir().join(format!("buoy-ignore-{}", std::process::id()));
        let store = IgnoreStore::new(dir.join("ignored.json").to_str().unwrap());
        assert!(store.toggle_url("https://a.example.com").unwrap());
        assert!(store.toggle_container("legacy").unwrap());
        assert_eq!(
            store.load(),
            IgnoreList {
                urls: vec!["https://a.example.com".into()],
                containers: vec!["legacy".into()],
            }
        );
        assert!(!store.toggle_url("https://a.example.com").unwrap());
        assert!(store.load().urls.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
