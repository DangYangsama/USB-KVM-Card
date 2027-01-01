//! Config in %APPDATA%\USB-KVM-Card\config.json; unreadable files are backed up.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use kvm_core::config::{Config, ConfigError, SCHEMA_VERSION};

pub fn config_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("USB-KVM-Card")
}

pub fn config_path() -> PathBuf {
    config_dir().join(kvm_core::config::FILE_NAME)
}

/// Origin of the configuration currently in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigOrigin {
    Existing,
    /// No file yet: a normal first start, not a warning.
    Missing,
    /// Unusable file, copied aside; automatic saves must not replace it.
    Unreadable {
        reason: String,
    },
}

impl ConfigOrigin {
    /// Reason automatic saves are blocked, if any.
    pub fn protection(&self) -> Option<String> {
        match self {
            Self::Unreadable { reason } => Some(format!(
                "{reason} The existing file was left untouched; apply settings to replace it."
            )),
            _ => None,
        }
    }
}

pub struct Loaded {
    /// Path read from and written back to.
    pub path: PathBuf,
    pub config: Config,
    pub origin: ConfigOrigin,
    pub warning: Option<String>,
}

pub fn load() -> Loaded {
    load_from(&config_path())
}

/// Load from `path`; split from [`load`] so tests use a temp dir.
pub fn load_from(path: &Path) -> Loaded {
    let path = path.to_path_buf();
    match std::fs::read_to_string(&path) {
        Ok(text) => match Config::from_json(&text) {
            Ok(config) => Loaded {
                path,
                config,
                origin: ConfigOrigin::Existing,
                warning: None,
            },
            Err(error) => {
                let backup = backup_path(&path);
                let (note, origin) = match std::fs::copy(&path, &backup) {
                    Ok(_) => (
                        format!(
                            "The configuration file could not be read ({error}). A copy was kept as {}. Defaults are used.",
                            backup.display()
                        ),
                        ConfigOrigin::Unreadable {
                            reason: format!("The configuration file could not be read ({error})."),
                        },
                    ),
                    Err(copy_error) => (
                        format!(
                            "The configuration file could not be read ({error}), and a copy could not be created ({copy_error}). Defaults are used."
                        ),
                        ConfigOrigin::Unreadable {
                            reason: format!(
                                "The configuration file could not be read ({error})."
                            ),
                        },
                    ),
                };
                log::error!("{note}");
                Loaded {
                    path,
                    config: Config::default(),
                    origin,
                    warning: Some(note),
                }
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // First start is normal; the file is created on the first save, not here.
            Loaded {
                path,
                config: Config::default(),
                origin: ConfigOrigin::Missing,
                warning: None,
            }
        }
        Err(error) => {
            let reason = format!("The configuration file could not be opened ({error}).");
            log::warn!("{reason}");
            Loaded {
                path,
                config: Config::default(),
                origin: ConfigOrigin::Unreadable {
                    reason: reason.clone(),
                },
                warning: Some(format!("{reason} Defaults are used.")),
            }
        }
    }
}

/// Write to a temp file then rename, so a crash never leaves a truncated config.
pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    let mut validated = config.clone();
    validated.schema_version = SCHEMA_VERSION;
    validated
        .validate()
        .map_err(|error: ConfigError| error.to_string())?;
    let text = validated.to_json().map_err(|error| error.to_string())?;

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, text)
        .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
    std::fs::rename(&temporary, path)
        .map_err(|error| format!("cannot replace {}: {error}", path.display()))?;
    Ok(())
}

fn backup_path(path: &Path) -> PathBuf {
    let mut candidate = path.with_extension("json.invalid");
    let mut counter = 1;
    while candidate.exists() {
        candidate = path.with_extension(format!("json.invalid{counter}"));
        counter += 1;
    }
    candidate
}

/// Background writer: the UI drops the newest config in a slot; one thread does all disk I/O.
pub struct Writer {
    pending: Arc<Mutex<Option<Config>>>,
    wake: Option<Sender<()>>,
    handle: Option<JoinHandle<()>>,
    /// Reason the on-disk file must not be replaced automatically.
    protection: Option<String>,
}

impl Writer {
    /// Start the writer; `protection` blocks automatic saves, `notify` gets each result.
    pub fn spawn<F>(path: PathBuf, protection: Option<String>, notify: F) -> Self
    where
        F: Fn(Result<(), String>) + Send + 'static,
    {
        let (wake, receiver) = channel::<()>();
        let pending: Arc<Mutex<Option<Config>>> = Arc::new(Mutex::new(None));
        let worker_pending = Arc::clone(&pending);
        let handle = std::thread::Builder::new()
            .name("kvm-config".to_string())
            .spawn(move || {
                // Each wake means the slot changed; write the newest value, older ones are stale.
                while receiver.recv().is_ok() {
                    let Some(config) = take(&worker_pending) else {
                        continue;
                    };
                    notify(save(&path, &config));
                }
                // Sender dropped: flush the pending value so the last choice is not lost.
                if let Some(config) = take(&worker_pending) {
                    notify(save(&path, &config));
                }
            })
            .expect("spawn config writer");
        Self {
            pending,
            wake: Some(wake),
            handle: Some(handle),
            protection,
        }
    }

    /// Queue a config; `explicit` user choices may replace a protected file.
    pub fn save(&mut self, config: Config, explicit: bool) {
        if let Some(reason) = &self.protection {
            if !explicit {
                log::warn!("configuration not saved: {reason}");
                return;
            }
            log::info!("replacing the configuration file named in the startup warning");
            self.protection = None;
        }
        *self
            .pending
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(config);
        if let Some(wake) = &self.wake {
            let _ = wake.send(());
        }
    }

    pub fn is_protected(&self) -> bool {
        self.protection.is_some()
    }

    /// Flush the pending write and join by dropping the sender first.
    pub fn shutdown(&mut self) {
        self.wake = None;
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn take(slot: &Arc<Mutex<Option<Config>>>) -> Option<Config> {
    slot.lock()
        .unwrap_or_else(|error| error.into_inner())
        .take()
}

/// Screenshot folder, created on demand.
pub fn screenshot_dir() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Pictures")
        .join("KVM-Card");
    let _ = std::fs::create_dir_all(&base);
    base
}

/// Resolves the active capture folder (`custom` when non-empty, else default `Pictures\KVM-Card`)
/// and creates it on demand.
pub fn resolve_capture_dir(custom: Option<&str>) -> Result<PathBuf, String> {
    let dir = match custom.map(str::trim).filter(|s| !s.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => screenshot_dir(),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    Ok(dir)
}

/// Picks a non-colliding file path `dir/<stem>.<ext>` (appending `-1`, `-2`, … if needed).
pub fn unique_output_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    for n in 1..10_000 {
        let candidate = dir.join(format!("{stem}-{n}.{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}.{}", std::process::id(), ext))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kvm_core::config::ThemePref;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "kvm-config-{tag}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("dir");
            Self { path }
        }

        fn file(&self) -> PathBuf {
            self.path.join("config.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn save_and_reload_round_trips() {
        let dir = TempDir::new("round-trip");
        let path = dir.file();
        let mut config = Config::default();
        config.interface.theme = ThemePref::Light;
        config.video.width = 1280;
        save(&path, &config).expect("save");

        let loaded = load_from(&path);
        assert_eq!(loaded.config.interface.theme, ThemePref::Light);
        assert_eq!(loaded.config.video.width, 1280);
        assert_eq!(loaded.origin, ConfigOrigin::Existing);
        assert!(loaded.warning.is_none());
    }

    #[test]
    fn a_missing_file_is_a_normal_first_start() {
        let dir = TempDir::new("first-start");
        let loaded = load_from(&dir.file());
        assert_eq!(loaded.origin, ConfigOrigin::Missing);
        assert!(
            loaded.warning.is_none(),
            "first start reported a warning: {:?}",
            loaded.warning
        );
        assert_eq!(loaded.config, Config::default());
        assert!(!dir.file().exists(), "load must not create the file");
    }

    #[test]
    fn invalid_config_is_copied_not_overwritten() {
        let dir = TempDir::new("broken");
        let path = dir.file();
        std::fs::write(&path, "{ broken").expect("write");

        let loaded = load_from(&path);
        assert!(
            matches!(loaded.origin, ConfigOrigin::Unreadable { .. }),
            "origin was {:?}",
            loaded.origin
        );
        assert!(loaded.warning.is_some());
        assert_eq!(loaded.config, Config::default());
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "{ broken");
        assert!(path.with_extension("json.invalid").exists());
    }

    #[test]
    fn a_newer_schema_is_protected_instead_of_replaced() {
        let dir = TempDir::new("newer");
        let path = dir.file();
        let future = format!(
            "{{\"schema_version\":{},\"video\":{{}}}}",
            SCHEMA_VERSION + 5
        );
        std::fs::write(&path, &future).expect("write");

        let loaded = load_from(&path);
        let reason = loaded
            .origin
            .protection()
            .expect("a newer version must be protected");
        assert!(reason.contains("update the client"), "{reason}");
        assert_eq!(std::fs::read_to_string(&path).expect("read"), future);
    }

    #[test]
    fn the_writer_persists_the_newest_configuration_off_thread() {
        let dir = TempDir::new("writer");
        let path = dir.file();
        let results: Arc<Mutex<Vec<Result<(), String>>>> = Arc::default();
        let notify_results = Arc::clone(&results);
        let mut writer = Writer::spawn(path.clone(), None, move |result| {
            notify_results
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .push(result);
        });

        let mut first = Config::default();
        first.video.width = 640;
        let mut last = Config::default();
        last.video.width = 1920;
        writer.save(first, false);
        writer.save(last, false);
        writer.shutdown();

        let text = std::fs::read_to_string(&path).expect("read");
        assert_eq!(Config::from_json(&text).expect("parse").video.width, 1920);
        let results = results.lock().unwrap_or_else(|error| error.into_inner());
        assert!(!results.is_empty(), "no write result was reported");
        assert!(results.iter().all(|result| result.is_ok()));
    }

    #[test]
    fn a_protected_file_survives_an_automatic_save() {
        let dir = TempDir::new("protected");
        let path = dir.file();
        let original = "{ broken".to_string();
        std::fs::write(&path, &original).expect("write");

        let mut writer = Writer::spawn(
            path.clone(),
            Some("the file could not be read".to_string()),
            |_| {},
        );
        assert!(writer.is_protected());
        writer.save(Config::default(), false);
        writer.shutdown();
        assert_eq!(
            std::fs::read_to_string(&path).expect("read"),
            original,
            "an automatic save replaced a file it could not read"
        );

        // An explicit save is the user's decision and replaces it.
        let mut writer = Writer::spawn(
            path.clone(),
            Some("the file could not be read".to_string()),
            |_| {},
        );
        writer.save(Config::default(), true);
        writer.shutdown();
        assert!(!writer.is_protected());
        let text = std::fs::read_to_string(&path).expect("read");
        assert_eq!(
            Config::from_json(&text).expect("parse").schema_version,
            SCHEMA_VERSION
        );
    }

    #[test]
    fn unique_output_path_avoids_overwriting_existing_files() {
        let dir = TempDir::new("unique-capture");
        let first = unique_output_path(&dir.path, "kvm-20260101-120000", "png");
        assert_eq!(first.file_name().unwrap(), "kvm-20260101-120000.png");
        std::fs::write(&first, b"a").expect("write first");

        let second = unique_output_path(&dir.path, "kvm-20260101-120000", "png");
        assert_eq!(second.file_name().unwrap(), "kvm-20260101-120000-1.png");
        std::fs::write(&second, b"b").expect("write second");

        let third = unique_output_path(&dir.path, "kvm-20260101-120000", "png");
        assert_eq!(third.file_name().unwrap(), "kvm-20260101-120000-2.png");
    }
}
