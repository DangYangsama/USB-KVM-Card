//! Browser `localStorage` configuration persistence with corrupt/newer-schema protection
//! plus JSON file import/export compatible with `kvm-desktop`'s `config.json`.

use kvm_core::config::{Config, ConfigError, MigrationReport, SCHEMA_VERSION};

/// Primary `localStorage` key storing the active JSON config.
pub const STORAGE_KEY: &str = "usb-kvm-card.config";
/// Backup key prefix when an unreadable or newer-schema config is preserved.
pub const BACKUP_KEY_PREFIX: &str = "usb-kvm-card.config.invalid";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigOrigin {
    Existing,
    Missing,
    Unreadable { reason: String },
}

impl ConfigOrigin {
    pub fn protection(&self) -> Option<String> {
        match self {
            Self::Unreadable { reason } => Some(format!(
                "{reason} The existing stored configuration was kept intact; apply settings to replace it."
            )),
            _ => None,
        }
    }
}

pub struct Loaded {
    pub config: Config,
    pub origin: ConfigOrigin,
    pub warning: Option<String>,
}

/// Abstract key-value store trait so corrupt/newer-schema protection can be unit-tested on host.
pub trait KeyValueStore {
    fn get_item(&self, key: &str) -> Result<Option<String>, String>;
    fn set_item(&mut self, key: &str, value: &str) -> Result<(), String>;
}

/// Load and validate `Config` from `store`; preserves unreadable or newer-schema JSON in a backup key.
pub fn load_from_store<S: KeyValueStore>(store: &mut S) -> Loaded {
    match store.get_item(STORAGE_KEY) {
        Ok(None) => Loaded {
            config: Config::default(),
            origin: ConfigOrigin::Missing,
            warning: None,
        },
        Ok(Some(text)) => match Config::from_json(&text) {
            Ok(config) => Loaded {
                config,
                origin: ConfigOrigin::Existing,
                warning: None,
            },
            Err(error) => {
                let backup_key = next_backup_key(store);
                let note = match store.set_item(&backup_key, &text) {
                    Ok(()) => format!(
                        "The stored configuration could not be read ({error}). A backup was saved under '{backup_key}'. Defaults are used."
                    ),
                    Err(copy_err) => format!(
                        "The stored configuration could not be read ({error}), and a backup could not be saved ({copy_err}). Defaults are used."
                    ),
                };
                log::error!("{note}");
                Loaded {
                    config: Config::default(),
                    origin: ConfigOrigin::Unreadable {
                        reason: format!("The stored configuration could not be read ({error})."),
                    },
                    warning: Some(note),
                }
            }
        },
        Err(error) => {
            let reason = format!("Browser storage could not be read ({error}).");
            log::warn!("{reason}");
            Loaded {
                config: Config::default(),
                origin: ConfigOrigin::Unreadable {
                    reason: reason.clone(),
                },
                warning: Some(format!("{reason} Defaults are used.")),
            }
        }
    }
}

fn next_backup_key<S: KeyValueStore>(store: &S) -> String {
    if store.get_item(BACKUP_KEY_PREFIX).ok().flatten().is_none() {
        return BACKUP_KEY_PREFIX.to_string();
    }
    for n in 1..1000 {
        let candidate = format!("{BACKUP_KEY_PREFIX}{n}");
        if store.get_item(&candidate).ok().flatten().is_none() {
            return candidate;
        }
    }
    format!("{BACKUP_KEY_PREFIX}_latest")
}

/// Validates and writes `config` to `store`, respecting corrupt-config `protection` unless `explicit`.
pub fn save_to_store<S: KeyValueStore>(
    store: &mut S,
    protection: &mut Option<String>,
    config: &Config,
    explicit: bool,
) -> Result<(), String> {
    if let Some(reason) = protection.as_ref() {
        if !explicit {
            log::warn!("configuration not saved: {reason}");
            return Ok(());
        }
        log::info!("replacing the protected configuration after an explicit user save");
        *protection = None;
    }
    let mut validated = config.clone();
    validated.schema_version = SCHEMA_VERSION;
    validated
        .validate()
        .map_err(|error: ConfigError| error.to_string())?;
    let text = validated.to_json().map_err(|error| error.to_string())?;
    store.set_item(STORAGE_KEY, &text)
}

/// Parses an imported `config.json` string and builds a user-facing `MigrationReport`.
pub fn parse_imported_json(
    file_name: &str,
    text: &str,
) -> Result<(Config, MigrationReport), String> {
    match Config::from_json(text) {
        Ok(config) => {
            let mut report = MigrationReport::default();
            report.notes.push(format!(
                "Imported {file_name} (schema version {}).",
                config.schema_version
            ));
            report.notes.push(format!(
                "{} shortcut preset(s) available.",
                config.presets.len()
            ));
            Ok((config, report))
        }
        Err(error) => Err(format!(
            "{file_name} is not a supported configuration: {error}"
        )),
    }
}

#[cfg(target_arch = "wasm32")]
mod web {
    use js_sys::Array;
    use kvm_core::config::Config;
    use kvm_ui::{PlatformEvent, Tone};
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::{JsCast, JsValue};
    use web_sys::{
        Blob, BlobPropertyBag, FileReader, HtmlAnchorElement, HtmlInputElement, Storage, Url,
    };

    use super::{load_from_store, parse_imported_json, save_to_store, KeyValueStore, Loaded};
    use crate::bus::EventBus;

    struct LocalStorageStore(Option<Storage>);

    impl LocalStorageStore {
        fn open() -> Self {
            let storage = web_sys::window()
                .and_then(|w| w.local_storage().ok())
                .flatten();
            Self(storage)
        }
    }

    impl KeyValueStore for LocalStorageStore {
        fn get_item(&self, key: &str) -> Result<Option<String>, String> {
            let Some(storage) = self.0.as_ref() else {
                return Err("localStorage is unavailable".to_string());
            };
            storage
                .get_item(key)
                .map_err(|err| format!("localStorage.getItem failed: {err:?}"))
        }

        fn set_item(&mut self, key: &str, value: &str) -> Result<(), String> {
            let Some(storage) = self.0.as_ref() else {
                return Err("localStorage is unavailable".to_string());
            };
            storage
                .set_item(key, value)
                .map_err(|err| format!("localStorage.setItem failed: {err:?}"))
        }
    }

    pub fn load() -> Loaded {
        let mut store = LocalStorageStore::open();
        load_from_store(&mut store)
    }

    pub struct WebConfigWriter {
        protection: Option<String>,
        bus: EventBus,
    }

    impl WebConfigWriter {
        pub fn new(protection: Option<String>, bus: EventBus) -> Self {
            Self { protection, bus }
        }

        pub fn save(&mut self, config: &Config, explicit: bool) {
            let mut store = LocalStorageStore::open();
            let result = save_to_store(&mut store, &mut self.protection, config, explicit);
            self.bus.push(PlatformEvent::ConfigSaved(result));
        }

        /// Triggers a browser download of `config.json` (100% compatible with `kvm-desktop`).
        pub fn export_json(&self, config: &Config) {
            let text = match config.to_json() {
                Ok(t) => t,
                Err(error) => {
                    self.bus.push(PlatformEvent::Notice {
                        tone: Tone::Danger,
                        text: format!("Configuration not exported: {error}"),
                    });
                    return;
                }
            };
            match trigger_text_download(kvm_core::config::FILE_NAME, "application/json", &text) {
                Ok(()) => self.bus.push(PlatformEvent::Notice {
                    tone: Tone::Success,
                    text: format!("Configuration exported as {}", kvm_core::config::FILE_NAME),
                }),
                Err(msg) => self.bus.push(PlatformEvent::Notice {
                    tone: Tone::Danger,
                    text: format!("Configuration not exported: {msg}"),
                }),
            }
        }

        /// Opens a browser `<input type="file" accept=".json">` chooser and imports `config.json`.
        pub fn import_json(&self) {
            let Some(document) = web_sys::window().and_then(|w| w.document()) else {
                return;
            };
            let Ok(el) = document.create_element("input") else {
                return;
            };
            let Ok(input) = el.dyn_into::<HtmlInputElement>() else {
                return;
            };
            input.set_type("file");
            input.set_accept(".json,application/json");
            let _ = input.style().set_property("display", "none");

            let bus = self.bus.clone();
            let input_clone = input.clone();
            let on_change = Closure::once(move || {
                let Some(files) = input_clone.files() else {
                    input_clone.remove();
                    return;
                };
                let Some(file) = files.get(0) else {
                    input_clone.remove();
                    return;
                };
                let file_name = file.name();
                let Ok(reader) = FileReader::new() else {
                    input_clone.remove();
                    return;
                };
                let reader_clone = reader.clone();
                let bus_done = bus.clone();
                let on_load = Closure::once(move || {
                    match reader_clone.result().ok().and_then(|v| v.as_string()) {
                        Some(text) => match parse_imported_json(&file_name, &text) {
                            Ok((config, report)) => bus_done.push(PlatformEvent::ConfigImported {
                                config: Box::new(config),
                                report: Box::new(report),
                            }),
                            Err(msg) => bus_done.push(PlatformEvent::ConfigImportFailed(msg)),
                        },
                        None => bus_done.push(PlatformEvent::ConfigImportFailed(format!(
                            "cannot read {file_name}"
                        ))),
                    }
                });
                reader.set_onload(Some(on_load.as_ref().unchecked_ref()));
                on_load.forget();
                let _ = reader.read_as_text(&file);
                input_clone.remove();
            });
            input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
            on_change.forget();

            if let Some(body) = document.body() {
                let _ = body.append_child(&input);
            }
            input.click();
        }
    }

    pub fn trigger_blob_download(filename: &str, blob: &Blob) -> Result<(), String> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or_else(|| "missing DOM document".to_string())?;
        let url = Url::create_object_url_with_blob(blob)
            .map_err(|err| format!("createObjectURL failed: {err:?}"))?;
        let anchor = document
            .create_element("a")
            .map_err(|err| format!("createElement(a) failed: {err:?}"))?
            .dyn_into::<HtmlAnchorElement>()
            .map_err(|_| "element is not HtmlAnchorElement".to_string())?;
        anchor.set_href(&url);
        anchor.set_download(filename);
        let _ = anchor.style().set_property("display", "none");
        if let Some(body) = document.body() {
            let _ = body.append_child(&anchor);
        }
        anchor.click();
        anchor.remove();
        // Revoke asynchronously after the download is queued.
        if let Some(window) = web_sys::window() {
            let revoke = Closure::once(move || {
                let _ = Url::revoke_object_url(&url);
            });
            let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                revoke.as_ref().unchecked_ref(),
                1000,
            );
            revoke.forget();
        }
        Ok(())
    }

    fn trigger_text_download(filename: &str, mime: &str, text: &str) -> Result<(), String> {
        let parts = Array::new();
        parts.push(&JsValue::from_str(text));
        let bag = BlobPropertyBag::new();
        bag.set_type(mime);
        let blob = Blob::new_with_str_sequence_and_options(&parts, &bag)
            .map_err(|err| format!("Blob creation failed: {err:?}"))?;
        trigger_blob_download(filename, &blob)
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::{load, trigger_blob_download, WebConfigWriter};

#[cfg(test)]
mod tests {
    use super::*;
    use kvm_core::config::ThemePref;
    use std::collections::HashMap;

    #[derive(Default)]
    struct MemStore(HashMap<String, String>);

    impl KeyValueStore for MemStore {
        fn get_item(&self, key: &str) -> Result<Option<String>, String> {
            Ok(self.0.get(key).cloned())
        }

        fn set_item(&mut self, key: &str, value: &str) -> Result<(), String> {
            self.0.insert(key.to_string(), value.to_string());
            Ok(())
        }
    }

    #[test]
    fn round_trip_and_missing_first_start_work() {
        let mut store = MemStore::default();
        let first = load_from_store(&mut store);
        assert_eq!(first.origin, ConfigOrigin::Missing);
        assert!(first.warning.is_none());

        let mut cfg = Config::default();
        cfg.interface.theme = ThemePref::Light;
        cfg.audio.volume = 0.75;
        let mut protection = first.origin.protection();
        save_to_store(&mut store, &mut protection, &cfg, false).unwrap();

        let reloaded = load_from_store(&mut store);
        assert_eq!(reloaded.origin, ConfigOrigin::Existing);
        assert_eq!(reloaded.config.interface.theme, ThemePref::Light);
        assert!((reloaded.config.audio.volume - 0.75).abs() < f32::EPSILON);
    }

    #[test]
    fn corrupt_or_newer_config_is_backed_up_and_protected_from_implicit_save() {
        let mut store = MemStore::default();
        let future = format!(r#"{{"schema_version":{}}}"#, SCHEMA_VERSION + 3);
        store.set_item(STORAGE_KEY, &future).unwrap();

        let loaded = load_from_store(&mut store);
        assert!(matches!(loaded.origin, ConfigOrigin::Unreadable { .. }));
        assert!(loaded.warning.is_some());
        assert_eq!(
            store.get_item(BACKUP_KEY_PREFIX).unwrap().as_deref(),
            Some(future.as_str())
        );

        let mut protection = loaded.origin.protection();
        assert!(protection.is_some());
        // Implicit save must NOT overwrite the protected key.
        save_to_store(&mut store, &mut protection, &Config::default(), false).unwrap();
        assert_eq!(
            store.get_item(STORAGE_KEY).unwrap().as_deref(),
            Some(future.as_str())
        );

        // Explicit save replaces it and clears protection.
        save_to_store(&mut store, &mut protection, &Config::default(), true).unwrap();
        assert!(protection.is_none());
        let after = load_from_store(&mut store);
        assert_eq!(after.origin, ConfigOrigin::Existing);
    }
}
