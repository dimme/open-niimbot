//! Settings and saved templates, kept as plain JSON files.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::error::Kind;
use crate::label::Label;
use crate::{Error, Result, gallery};

/// A folder from the environment. Empty variables count as missing.
pub fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

pub fn home_dir() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

pub fn config_dir() -> PathBuf {
    if let Some(folder) = env_dir("OPEN_NIIMBOT_CONFIG") {
        return folder;
    }
    let base = if cfg!(windows) {
        env_dir("APPDATA").unwrap_or_else(|| home_dir().join("AppData/Roaming"))
    } else if cfg!(target_os = "macos") {
        home_dir().join("Library/Application Support")
    } else {
        env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home_dir().join(".config"))
    };
    base.join("open-niimbot")
}

/// Replace a file in one step, so readers never see half of it.
fn write(path: &Path, text: &str) -> Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    let temporary = folder.join(format!(".tmp-{}", std::process::id()));
    let written = std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::File::create(&temporary))
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&temporary, path));
    written.map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        Error::file(path, error)
    })
}

pub fn read_text(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).map_err(|error| Error::file(path, error))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// As for `--printer`, or nothing to find it.
    pub printer: Option<String>,
    /// Default label size in mm.
    pub width: f64,
    pub height: f64,
}

impl Default for Config {
    fn default() -> Self {
        Self { printer: None, width: 50.0, height: 30.0 }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_dir().join("config.json");
        let damaged = |reason: &str| {
            Error::other(format!("The settings file {} is damaged: {reason}", path.display()))
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(Error::file(&path, error)),
        };
        let data: Value = serde_json::from_str(&text).map_err(|e| damaged(&e.to_string()))?;
        if !data.is_object() {
            return Err(damaged("it is not a JSON object"));
        }
        let number = |name: &str, default: f64| match &data[name] {
            Value::Null => Ok(default),
            value => value.as_f64().ok_or_else(|| damaged(&format!("'{name}' is not a number"))),
        };
        let printer = match &data["printer"] {
            Value::Null => None,
            Value::String(printer) => Some(printer.clone()),
            _ => return Err(damaged("'printer' is not text")),
        };
        let default = Self::default();
        let (width, height) = (number("width", default.width)?, number("height", default.height)?);
        Ok(Self { printer, width, height })
    }

    pub fn save(&self) -> Result<()> {
        let data = json!({ "printer": self.printer, "width": self.width, "height": self.height });
        let text = serde_json::to_string_pretty(&data).expect("settings are plain data") + "\n";
        write(&config_dir().join("config.json"), &text)
    }
}

// Templates

pub fn template_path(name: &str) -> Result<PathBuf> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let usable = name.starts_with(word)
        && name.chars().all(|c| word(c) || " .-".contains(c))
        && name.chars().count() <= 64;
    if !usable {
        return Err(Error::label(format!(
            "{name:?} is not a usable template name. Use letters, digits, spaces, '.', '-', '_'."
        )));
    }
    Ok(config_dir().join("templates").join(format!("{name}.json")))
}

pub fn list_templates() -> Vec<String> {
    let files = std::fs::read_dir(config_dir().join("templates")).into_iter().flatten().flatten();
    let mut names: Vec<String> = files
        .filter_map(|file| file.file_name().to_str()?.strip_suffix(".json").map(str::to_owned))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

fn no_template(name: &str) -> Error {
    Error::new(Kind::TemplateNotFound, format!("There is no template named {name:?}."))
}

/// Load a saved template, or else the ready-made design of that name.
pub fn load_template(name: &str) -> Result<Label> {
    let path = template_path(name)?;
    match std::fs::read_to_string(&path) {
        Ok(text) => Label::from_json(&text),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            gallery::load(name).ok_or_else(|| no_template(name))
        }
        Err(error) => Err(Error::file(&path, error)),
    }
}

pub fn save_template(name: &str, label: &Label) -> Result<PathBuf> {
    label.validate()?;
    let path = template_path(name)?;
    write(&path, &label.to_json())?;
    Ok(path)
}

pub fn delete_template(name: &str) -> Result<()> {
    let path = template_path(name)?;
    std::fs::remove_file(&path).map_err(|error| match error.kind() {
        ErrorKind::NotFound => no_template(name),
        _ => Error::file(&path, error),
    })
}
