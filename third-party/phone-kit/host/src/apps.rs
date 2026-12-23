//! Apps live in `scripts/phone_kit/apps/<id>/` with an `app.json`:
//! `{"label": "Wallet", "entry": "index.html", "icon": "icon.png"}` (entry and icon optional).
//! The folder name is the app's id: lowercase letters, digits and `-`.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Manifest {
    label: String,
    #[serde(default)]
    entry: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    files: HashMap<String, FileRule>,
    #[serde(default)]
    capture_on_demand: bool,
    #[serde(default)]
    capture_scale: Option<f64>,
    #[serde(default)]
    native_player: bool,
}

pub fn native_player(root: &Path, id: &str) -> bool {
    id == "yandex-music" && read(root, id).is_some_and(|m| m.native_player)
}

/// Static apps can request a new handset texture only when their UI changes.
pub fn capture_settings(root: &Path, id: &str) -> (bool, f64) {
    let Some(m) = read(root, id) else { return (false, 2.0) };
    let scale = m.capture_scale.filter(|s| s.is_finite() && (1.0..=2.0).contains(s)).unwrap_or(2.0);
    (m.capture_on_demand, scale)
}

/// A file outside phone-kit that an app may use, named in its app.json:
/// `"files": {"state": {"paths": ["{mods}/some.mod/state.json", "{game}/x/state.json"], "access": "read"}}`.
/// `{mods}` is the folder VISE is in, `{game}` the folder above it. The first path that exists is used, else
/// the first whose folder exists.
#[derive(Deserialize, Clone)]
pub struct FileRule {
    pub paths: Vec<String>,
    pub access: Access,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Append,
    Write,
}

/// An app's files, resolved: name -> (candidate paths inside the game folder, access).
pub fn files(root: &Path, id: &str) -> HashMap<String, (Vec<PathBuf>, Access)> {
    let Some(m) = read(root, id) else { return HashMap::new() };
    // Keystone uses <game>\mods\<vise>\scripts\phone_kit; standalone VISE
    // uses <runner>\scripts\phone_kit. Keep both confined to the runner.
    let Some(vise) = root.parent().and_then(Path::parent) else { return HashMap::new() };
    let (game, mods) = match vise.parent().filter(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("mods"))) {
        Some(mods) => (mods.parent().unwrap_or(vise).to_path_buf(), mods.to_path_buf()),
        None => (vise.to_path_buf(), vise.join("mods")),
    };
    let mut out = HashMap::new();
    for (name, rule) in m.files {
        let mut paths = Vec::new();
        for p in &rule.paths {
            let p = p.replace("{mods}", &mods.to_string_lossy()).replace("{game}", &game.to_string_lossy());
            let p = PathBuf::from(p);
            // Plain paths only: no "..", no other drive, nothing outside the game folder.
            if p.components().any(|c| matches!(c, Component::ParentDir)) || !p.starts_with(&game) {
                crate::log(format!("apps/{id}: file {name}: {} is outside the game folder, ignored", p.display()));
                continue;
            }
            paths.push(p);
        }
        if !paths.is_empty() {
            out.insert(name, (paths, rule.access));
        }
    }
    out
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn safe_file(name: &str) -> bool {
    !name.is_empty() && !name.contains("..") && !name.starts_with(['/', '\\']) && !name.contains(':')
}

fn read(root: &Path, id: &str) -> Option<Manifest> {
    if !valid_id(id) {
        return None;
    }
    let text = std::fs::read_to_string(root.join("apps").join(id).join("app.json")).ok()?;
    match serde_json::from_str::<Manifest>(text.trim_start_matches('\u{feff}')) {
        Ok(m) => Some(m),
        Err(e) => {
            crate::log(format!("apps/{id}/app.json: {e}"));
            None
        }
    }
}

/// Every app, sorted by id, as the runtime wants it: id, label and the icon's path inside scripts\.
pub fn scan(root: &Path) -> Vec<Value> {
    let mut ids: Vec<String> = std::fs::read_dir(root.join("apps"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    ids.sort();
    let mut list = Vec::new();
    for id in ids {
        let Some(m) = read(root, &id) else { continue };
        let entry = m.entry.clone().unwrap_or_else(|| "index.html".into());
        if !safe_file(&entry) || !root.join("apps").join(&id).join(&entry).is_file() {
            crate::log(format!("apps/{id}: entry {entry} is missing"));
            continue;
        }
        let icon = m
            .icon
            .filter(|i| safe_file(i) && root.join("apps").join(&id).join(i).is_file())
            .map(|i| format!("phone_kit/apps/{id}/{i}"));
        list.push(json!({"id": id, "label": m.label, "icon": icon}));
    }
    list
}

/// The page an app opens with, if the app exists.
pub fn entry(root: &Path, id: &str) -> Option<String> {
    let m = read(root, id)?;
    let entry = m.entry.unwrap_or_else(|| "index.html".into());
    (safe_file(&entry) && root.join("apps").join(id).join(&entry).is_file()).then_some(entry.replace('\\', "/"))
}
