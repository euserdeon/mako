//! Sonari's answers to the Chrome Web Store's own buttons (`store.js` asks): which extensions are
//! installed, an extension's status, installing (with Sonari's own confirmation), turning one off
//! and removing it. The store learns of changes through `chrome.management`'s events.

use serde_json::{Value, json};

use super::extensions::{self, Job};
use super::web::{ExtensionInfo, ExtensionOp};
use super::{SonariApp, web};

/// A store call that waits for Sonari: the tab, the call's own number and the extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct StoreWait {
    pub tab: u64,
    pub reply: u64,
    pub ext: String,
}

/// What `chrome.management` says of an installed extension.
/// Words the store's page reads back as Chrome says them (its `lastError`), not shown by Sonari.
const fn store_words(words: &'static str) -> &'static str {
    words
}

fn info(ext: &ExtensionInfo) -> Value {
    let manifest = extensions::folder_of(&ext.id).and_then(|f| extensions::read_manifest(&f));
    let (version, description) = manifest.map(|m| (m.version, m.description)).unwrap_or_default();
    json!({
        "id": ext.id,
        "name": ext.name,
        "shortName": ext.name,
        "description": description,
        "version": version,
        "enabled": ext.enabled,
        "mayDisable": true,
        "mayEnable": true,
        "isApp": false,
        "type": "extension",
        "installType": "normal",
        "offlineEnabled": false,
        "optionsUrl": "",
        "homepageUrl": "",
        "permissions": [],
        "hostPermissions": [],
        "icons": [],
    })
}

impl SonariApp {
    fn store_reply(&self, tab: u64, reply: u64, result: Value, error: Option<&str>) {
        let mut message = json!({"sonari": "store", "reply": reply, "result": result});
        if let Some(error) = error {
            message["error"] = json!(error);
        }
        self.web.post_json(tab, &message.to_string());
    }

    /// Tells every store page that an extension came or went.
    pub(super) fn store_event(&self, event: &str, info: Value) {
        let message = json!({"sonari": "store", "event": event, "info": info}).to_string();
        for tab in self.tabs.everything().filter(|t| t.url.starts_with("https://chromewebstore.google.com/")) {
            self.web.post_json(tab.id, &message);
        }
    }

    fn installed(&self, id: &str) -> Option<&ExtensionInfo> {
        self.engine_extensions.iter().find(|e| e.id == id)
    }

    /// A call from the store's page in tab `tab`.
    pub(super) fn store_message(&mut self, tab: u64, message: &str) {
        let Ok(m) = serde_json::from_str::<Value>(message) else {
            return;
        };
        let (Some(op), Some(reply)) = (m["op"].as_str(), m["id"].as_u64()) else {
            return;
        };
        let ext = m["ext"].as_str().unwrap_or_default().to_string();
        match op {
            "all" => {
                let all: Vec<Value> = self.engine_extensions.iter().map(info).collect();
                self.store_reply(tab, reply, Value::Array(all), None);
            }
            "status" => {
                let status = match self.installed(&ext) {
                    Some(e) if e.enabled => "enabled",
                    Some(_) => "disabled",
                    None => "installable",
                };
                self.store_reply(tab, reply, json!(status), None);
            }
            "version" => self.store_reply(tab, reply, json!(web::engine_version()), None),
            "begin" => {
                let id = m["details"]["id"].as_str().unwrap_or_default().to_string();
                if self.private || self.installer.busy || self.pending_install.is_some() || id.is_empty() {
                    let error = self.strings().ext_working;
                    return self.store_reply(tab, reply, json!("install_in_progress"), Some(error));
                }
                self.store_begin = Some(StoreWait { tab, reply, ext: id.clone() });
                let engine = web::engine_version();
                let major = engine.split('.').next().filter(|m| !m.is_empty()).unwrap_or("140").to_string();
                self.add_extension(Job::Store(id, format!("{major}.0.0.0")));
            }
            "complete" => {
                if self.installed(&ext).is_some() {
                    self.store_reply(tab, reply, Value::Null, None);
                } else {
                    self.store_complete.push(StoreWait { tab, reply, ext });
                }
            }
            "uninstall" => {
                if let Some(n) = self.engine_extensions.iter().position(|e| e.id == ext) {
                    self.remove_extension(n);
                    self.store_event("uninstalled", json!(ext));
                }
                self.store_reply(tab, reply, Value::Null, None);
            }
            "enable" => {
                let on = m["enabled"].as_bool().unwrap_or(true);
                self.web.extensions(ExtensionOp::Enable(ext.clone(), on));
                self.extensions_changed = true;
                if let Some(e) = self.installed(&ext) {
                    let mut now = info(e);
                    now["enabled"] = json!(on);
                    self.store_event(if on { "enabled" } else { "disabled" }, now);
                }
                self.store_reply(tab, reply, Value::Null, None);
            }
            _ => self.store_reply(tab, reply, Value::Null, None),
        }
    }

    /// The person answered Sonari's confirmation of a store install (or it could not be got).
    pub(super) fn store_answered(&mut self, added: bool, error: Option<&str>) {
        if let Some(wait) = self.store_begin.take() {
            let (result, error) = match (added, error) {
                (true, _) => (json!(""), None),
                (false, None) => (json!("user_cancelled"), Some(store_words("User cancelled install"))),
                (false, Some(error)) => (json!("install_error"), Some(error)),
            };
            self.store_reply(wait.tab, wait.reply, result, error);
        }
    }

    /// The engine added extension `id`: the store's waiting `completeInstall` ends, and its
    /// pages hear of it.
    pub(super) fn store_added(&mut self, id: &str, name: &str) {
        let waits = std::mem::take(&mut self.store_complete);
        let (done, rest): (Vec<StoreWait>, Vec<StoreWait>) = waits.into_iter().partition(|w| w.ext == id);
        self.store_complete = rest;
        for wait in done {
            self.store_reply(wait.tab, wait.reply, Value::Null, None);
        }
        let ext = ExtensionInfo {
            id: id.to_string(),
            name: name.to_string(),
            enabled: true,
        };
        self.store_event("installed", info(&ext));
    }

    /// The engine would not add it: a waiting `completeInstall` says so.
    pub(super) fn store_failed(&mut self, error: &str) {
        for wait in std::mem::take(&mut self.store_complete) {
            self.store_reply(wait.tab, wait.reply, Value::Null, Some(error));
        }
    }
}
