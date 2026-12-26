use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::snapshot::Threshold;
use crate::units::UnixMillis;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct DaemonSettings {
    pub thresholds: Vec<Threshold>,
    pub interval: Duration,
    pub live_checks: bool,
    pub idle_exit: Duration,
}

impl Default for DaemonSettings {
    fn default() -> Self {
        Self {
            thresholds: Threshold::ALL.to_vec(),
            interval: Duration::from_secs(1),
            live_checks: true,
            idle_exit: Duration::from_secs(120),
        }
    }
}

impl DaemonSettings {
    pub const LONGEST: Duration = Duration::from_secs(24 * 3600);

    pub fn config_hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SavedSettings {
    pub settings: DaemonSettings,
    pub file: Option<PathBuf>,
    pub read_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DaemonConfig {
    pub settings: DaemonSettings,
    pub saved: SavedSettings,
}

impl DaemonConfig {
    pub fn new(settings: DaemonSettings, file: Option<&Path>, read_at: UnixMillis) -> Self {
        Self {
            settings: settings.clone(),
            saved: SavedSettings {
                settings,
                file: file.map(real_path),
                read_at,
            },
        }
    }

    pub fn adopt(&mut self, next: SavedSettings) {
        let (now, before, new) = (&mut self.settings, &self.saved.settings, &next.settings);
        if new.thresholds != before.thresholds {
            now.thresholds.clone_from(&new.thresholds);
        }
        if new.interval != before.interval {
            now.interval = new.interval;
        }
        if new.live_checks != before.live_checks {
            now.live_checks = new.live_checks;
        }
        if new.idle_exit != before.idle_exit {
            now.idle_exit = new.idle_exit;
        }
        self.saved = next;
    }
}

fn real_path(file: &Path) -> PathBuf {
    let file = std::path::absolute(file).unwrap_or_else(|_| file.into());
    let real = file.ancestors().find_map(|known| {
        let rest = file.strip_prefix(known).ok()?;
        Some(known.canonicalize().ok()?.join(rest))
    });
    real.unwrap_or(file)
}

impl Deref for DaemonConfig {
    type Target = DaemonSettings;

    fn deref(&self) -> &DaemonSettings {
        &self.settings
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ViewSettings {
    pub show_account_email: bool,
    pub full_cmd: bool,
    pub line_format: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every(seconds: u64) -> DaemonSettings {
        DaemonSettings {
            interval: Duration::from_secs(seconds),
            ..DaemonSettings::default()
        }
    }

    #[test]
    fn a_config_file_is_the_same_one_under_every_spelling() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles");
        let link = dir.path().join("config");
        std::fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let spelled = |path: &Path| {
            DaemonConfig::new(every(1), Some(path), UnixMillis(0))
                .saved
                .file
        };
        let file = real.join("pitwall/config.toml");
        let missing = spelled(&file);
        assert_eq!(spelled(&link.join("pitwall/config.toml")), missing);

        std::fs::create_dir(real.join("pitwall")).unwrap();
        std::fs::write(&file, "").unwrap();
        assert_eq!(
            spelled(&link.join("../config/pitwall/config.toml")),
            missing
        );
        assert_ne!(spelled(&real.join("other.toml")), missing);
    }

    #[test]
    fn only_what_changed_in_the_file_replaces_what_the_daemon_started_with() {
        let read = |settings| DaemonConfig::new(settings, None, UnixMillis(0)).saved;
        let mut daemon = DaemonConfig {
            settings: every(5),
            saved: read(every(1)),
        };
        daemon.adopt(read(DaemonSettings {
            live_checks: false,
            ..every(1)
        }));
        let expected = DaemonSettings {
            live_checks: false,
            ..every(5)
        };
        assert_eq!(*daemon, expected);

        daemon.adopt(read(every(2)));
        assert_eq!(*daemon, every(2));
    }
}
