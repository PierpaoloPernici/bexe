//! Bexe settings and Basalt configuration discovery.
//!
//! The TOML file in this module belongs to Bexe. Basalt configuration files
//! remain JSON and are parsed here only to build a small, non-secret preview.

use glob::glob;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Read {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid configuration {path}: {message}")]
    Invalid { path: String, message: String },
    #[error("invalid discovery pattern {pattern}: {message}")]
    Pattern { pattern: String, message: String },
    #[error(
        "no bexe.toml found (checked {}). Run 'bexe init' to configure Bexe, or run 'bexe' inside your Basalt directory.",
        format_searched_paths(.searched)
    )]
    MissingConfig { searched: Vec<PathBuf> },
}

fn format_searched_paths(searched: &[PathBuf]) -> String {
    if searched.is_empty() {
        "no default paths".to_owned()
    } else {
        searched
            .iter()
            .map(|path| path.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl ConfigError {
    fn invalid(path: &Path, message: impl Into<String>) -> Self {
        Self::Invalid {
            path: path.display().to_string(),
            message: message.into(),
        }
    }

    fn read(path: &Path, source: std::io::Error) -> Self {
        Self::Read {
            path: path.display().to_string(),
            source,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TerminalMode {
    #[default]
    Auto,
    Always,
    Never,
}

/// Background release update check mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UpdateCheckMode {
    #[default]
    Auto,
    Off,
}

/// Local launcher settings. Paths are resolved when the TOML file is loaded.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BexeConfig {
    pub basalt_root: PathBuf,
    pub basalt_exe: PathBuf,
    pub default_config: PathBuf,
    pub config_dir: PathBuf,
    pub config_pattern: String,
    pub api_key_file: PathBuf,
    pub python: Option<String>,
    /// Terminal status reporting mode. Accepts the legacy `rex` key.
    #[serde(alias = "rex")]
    pub terminal: TerminalMode,
    /// Background release update check mode (`auto` or `off`).
    pub update_check: UpdateCheckMode,
}

impl Default for BexeConfig {
    fn default() -> Self {
        Self {
            basalt_root: PathBuf::from(".."),
            basalt_exe: PathBuf::from(if cfg!(windows) {
                "bin/basalt.exe"
            } else {
                "bin/basalt"
            }),
            default_config: PathBuf::from("basalt_config.json"),
            config_dir: PathBuf::from("."),
            config_pattern: String::from("basalt_config*.json"),
            api_key_file: PathBuf::from(".api-key"),
            python: None,
            terminal: TerminalMode::Auto,
            update_check: UpdateCheckMode::Auto,
        }
    }
}

impl BexeConfig {
    /// Reads a Bexe TOML file and resolves its paths relative to that file and
    /// then relative to `basalt_root`.
    pub fn load(path: impl AsRef<Path>) -> Result<Self, ConfigError> {
        let path = path.as_ref();
        let bytes = fs::read(path).map_err(|source| ConfigError::read(path, source))?;
        let text = String::from_utf8(bytes)
            .map_err(|error| ConfigError::invalid(path, format!("not valid UTF-8: {error}")))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut config: Self = toml::from_str(text)
            .map_err(|error| ConfigError::invalid(path, format!("invalid TOML: {error}")))?;
        let absolute =
            std::path::absolute(path).map_err(|source| ConfigError::read(path, source))?;
        let base = absolute.parent().unwrap_or_else(|| Path::new("."));
        config.resolve(base);
        Ok(config)
    }

    /// Builds a default configuration rooted at `root` without requiring a
    /// `bexe.toml` file.
    pub fn for_basalt_root(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        let base = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        let mut config = Self {
            basalt_root: PathBuf::from("."),
            ..Self::default()
        };
        config.resolve(&base);
        config
    }

    fn resolve(&mut self, base: &Path) {
        let root = resolve_path(base, &self.basalt_root);
        self.basalt_exe = resolve_path(&root, &self.basalt_exe);
        self.default_config = resolve_path(&root, &self.default_config);
        self.config_dir = resolve_path(&root, &self.config_dir);
        self.api_key_file = resolve_path(&root, &self.api_key_file);
        self.basalt_root = root;
    }
}

fn resolve_path(base: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    };
    normalize_path(&joined)
}

/// Lexically removes `.` and `..` without touching the filesystem or following
/// symlinks. This keeps paths with spaces intact and works on every platform.
fn normalize_path(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    let mut normal_components = 0usize;
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => {
                result.push(component.as_os_str());
                normal_components = 0;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if normal_components > 0 {
                    result.pop();
                    normal_components -= 1;
                } else if !result.has_root() {
                    result.push(component.as_os_str());
                }
            }
            Component::Normal(_) => {
                result.push(component.as_os_str());
                normal_components += 1;
            }
        }
    }
    result
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPreview {
    /// The `.basalt` path for a model entry; for an adapter entry, the alias
    /// of the base entry it adapts.
    pub model: String,
    /// The base entry's alias when this entry is an adapter of it.
    pub base: Option<String>,
    /// Adapter file paths declared on this model or adapter entry.
    pub adapters: Vec<String>,
    pub alias: Option<String>,
    pub context: Option<String>,
    pub quantization: Option<String>,
    pub devices: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPreview {
    pub path: PathBuf,
    pub host: Option<String>,
    pub port: Option<String>,
    pub listen_fd: Option<String>,
    pub models: Vec<ModelPreview>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveredConfig {
    Valid(ConfigPreview),
    Invalid { path: PathBuf, error: String },
}

impl DiscoveredConfig {
    pub fn path(&self) -> &Path {
        match self {
            Self::Valid(preview) => &preview.path,
            Self::Invalid { path, .. } => path,
        }
    }

    pub fn preview(&self) -> Option<&ConfigPreview> {
        match self {
            Self::Valid(preview) => Some(preview),
            Self::Invalid { .. } => None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Valid(_) => None,
            Self::Invalid { error, .. } => Some(error),
        }
    }
}

/// Returns whether `dir` appears to be a Basalt root containing the
/// platform's Basalt executable.
pub fn has_basalt_executable(dir: &Path) -> bool {
    dir.join(if cfg!(windows) {
        "bin/basalt.exe"
    } else {
        "bin/basalt"
    })
    .is_file()
}

/// Discovers Basalt JSON files matching the configured pattern. A malformed
/// file produces an `Invalid` entry and does not stop the other files.
pub fn discover(config: &BexeConfig) -> Result<Vec<DiscoveredConfig>, ConfigError> {
    let pattern = config.config_dir.join(&config.config_pattern);
    let pattern_text = pattern.to_string_lossy().into_owned();
    let paths = glob(&pattern_text).map_err(|error| ConfigError::Pattern {
        pattern: pattern_text.clone(),
        message: error.to_string(),
    })?;
    let mut discovered = Vec::new();
    for path in paths {
        let path =
            path.map_err(|error| ConfigError::invalid(error.path(), error.error().to_string()))?;
        if !path.is_file() || is_totals_file(&path) {
            continue;
        }
        let entry = match read_basalt_config(&path) {
            Ok(preview) => DiscoveredConfig::Valid(preview),
            Err(error) => DiscoveredConfig::Invalid {
                path: path.clone(),
                error: error.to_string(),
            },
        };
        discovered.push(entry);
    }
    discovered.sort_by_cached_key(|entry| discovery_sort_key(entry.path(), &config.default_config));
    Ok(discovered)
}

fn discovery_sort_key(path: &Path, default_config: &Path) -> (bool, String, PathBuf) {
    let is_default = path == default_config
        || path.file_name().is_some_and(|name| {
            name.to_string_lossy()
                .eq_ignore_ascii_case("basalt_config.json")
        });
    let stem = path
        .file_stem()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    (!is_default, stem, path.to_path_buf())
}

fn is_totals_file(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|name| {
            name.split(|character: char| !character.is_ascii_alphanumeric())
                .any(|part| part == "totals")
        })
}

/// Reads one Basalt JSON file and returns only declared, non-secret preview
/// fields. Full engine and setting validation is intentionally left to Basalt.
pub fn read_basalt_config(path: &Path) -> Result<ConfigPreview, ConfigError> {
    let bytes = fs::read(path).map_err(|source| ConfigError::read(path, source))?;
    let text = String::from_utf8(bytes)
        .map_err(|error| ConfigError::invalid(path, format!("not valid UTF-8: {error}")))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let cleaned = strip_line_comments(text);
    let value: Value = serde_json::from_str(&cleaned)
        .map_err(|error| ConfigError::invalid(path, format!("not valid JSON: {error}")))?;
    preview_from_value(&value, path)
}

/// Blanks `//` comments outside strings while preserving line and column
/// positions for the JSON parser.
fn strip_line_comments(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut output = characters.clone();
    let mut quoted = false;
    let mut escaped = false;
    let mut index = 0usize;
    while index < characters.len() {
        let character = characters[index];
        if quoted {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                quoted = false;
            }
            index += 1;
            continue;
        }
        if character == '"' {
            quoted = true;
            index += 1;
            continue;
        }
        if character == '/' && characters.get(index + 1) == Some(&'/') {
            while index < characters.len() && characters[index] != '\n' {
                output[index] = ' ';
                index += 1;
            }
            continue;
        }
        index += 1;
    }
    output.into_iter().collect()
}

const ADAPTER_OPTIONS: &[&str] = &[
    "temperature",
    "top-p",
    "top-k",
    "min-p",
    "presence-penalty",
    "frequency-penalty",
    "repetition-penalty",
    "penalty-last-n",
    "seed",
    "reasoning-effort",
    "reasoning-budget-tokens",
    "reasoning-wrap-up",
    "thinking-loop-tokens",
    "thinking-max-codeblocks",
    "answer-room",
    "fit-max-tokens",
];

fn parse_adapter_paths(
    value: &Value,
    where_key: &str,
    path: &Path,
) -> Result<Vec<String>, ConfigError> {
    let items: &[Value] = match value {
        Value::Array(items) => {
            if items.is_empty() {
                return Err(ConfigError::invalid(
                    path,
                    format!("{where_key}: an empty list names no file"),
                ));
            }
            items.as_slice()
        }
        other => std::slice::from_ref(other),
    };
    let mut files = Vec::with_capacity(items.len());
    let mut decode_only_seen: Option<bool> = None;
    for item in items {
        let mut item_decode_only = false;
        let file = match item {
            Value::String(file) => validate_adapter_file(file, where_key, path)?,
            Value::Object(spec) => {
                for key in spec.keys() {
                    if !matches!(
                        key.as_str(),
                        "file" | "scale" | "layers" | "mode" | "decode-only"
                    ) {
                        return Err(ConfigError::invalid(
                            path,
                            format!(
                                "{where_key}: {key:?} is not a setting of an adapter (file, scale, layers, mode, decode-only)"
                            ),
                        ));
                    }
                }
                let raw_file = spec.get("file").and_then(Value::as_str).ok_or_else(|| {
                    ConfigError::invalid(
                        path,
                        format!("{where_key}: \"file\" names the adapter's file or folder"),
                    )
                })?;
                let file = validate_adapter_file(raw_file, where_key, path)?;
                if let Some(scale) = spec.get("scale")
                    && !scale
                        .as_f64()
                        .is_some_and(|number| number.is_finite() && number != 0.0)
                {
                    return Err(ConfigError::invalid(
                        path,
                        format!("{where_key}: scale is a finite number other than 0"),
                    ));
                }
                if let Some(layers) = spec.get("layers") {
                    let valid_layers = match layers.as_array() {
                        Some(pair) if pair.len() == 2 => {
                            match (pair[0].as_u64(), pair[1].as_u64()) {
                                (Some(first), Some(last)) => first <= last,
                                _ => false,
                            }
                        }
                        _ => false,
                    };
                    if !valid_layers {
                        return Err(ConfigError::invalid(
                            path,
                            format!("{where_key}: layers is [first, last]"),
                        ));
                    }
                }
                if let Some(mode) = spec.get("mode")
                    && !matches!(mode.as_str(), Some("add" | "project"))
                {
                    return Err(ConfigError::invalid(
                        path,
                        format!("{where_key}: mode is add or project"),
                    ));
                }
                if let Some(decode_only) = spec.get("decode-only") {
                    item_decode_only = decode_only.as_bool().ok_or_else(|| {
                        ConfigError::invalid(
                            path,
                            format!("{where_key}: decode-only is true or false"),
                        )
                    })?;
                }
                file
            }
            _ => {
                return Err(ConfigError::invalid(
                    path,
                    format!("{where_key}: a file, {{\"file\": FILE, ...}} or a list of these"),
                ));
            }
        };
        if let Some(seen) = decode_only_seen {
            if seen != item_decode_only {
                return Err(ConfigError::invalid(
                    path,
                    format!(
                        "{where_key}: decode-only must match across every file of the same adapter"
                    ),
                ));
            }
        } else {
            decode_only_seen = Some(item_decode_only);
        }
        files.push(file.to_owned());
    }
    Ok(files)
}

fn validate_adapter_file<'a>(
    file: &'a str,
    where_key: &str,
    path: &Path,
) -> Result<&'a str, ConfigError> {
    if file.trim().is_empty() || file.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return Err(ConfigError::invalid(
            path,
            format!("{where_key}: \"file\" names the adapter's file or folder"),
        ));
    }
    if [",name=", ",scale=", ",layers=", ",mode=", ",decode-only="]
        .iter()
        .any(|directive| file.contains(directive))
    {
        return Err(ConfigError::invalid(
            path,
            format!(
                "{where_key}: {file}: a path with ,name= ,scale= ,layers= ,mode= or ,decode-only= in it cannot be given to the engine"
            ),
        ));
    }
    Ok(file)
}

fn preview_from_value(value: &Value, path: &Path) -> Result<ConfigPreview, ConfigError> {
    let root = value
        .as_object()
        .ok_or_else(|| ConfigError::invalid(path, "expected a JSON object"))?;
    if let Some(version) = root.get("version")
        && version.as_u64() != Some(2)
    {
        return Err(ConfigError::invalid(
            path,
            "Basalt configuration version must be 2",
        ));
    }
    for key in root.keys() {
        if !matches!(key.as_str(), "version" | "server" | "engine" | "models") {
            return Err(ConfigError::invalid(
                path,
                format!("unexpected top-level key {key:?}"),
            ));
        }
    }
    let server = section(root.get("server"), "server", path)?;
    let engine = section(root.get("engine"), "engine", path)?;
    let models = root
        .get("models")
        .and_then(Value::as_array)
        .filter(|models| !models.is_empty())
        .ok_or_else(|| ConfigError::invalid(path, "\"models\" must be a non-empty array"))?;
    let engine_context = engine
        .get("max-context")
        .and_then(|value| value_text(value));
    let engine_kv = engine.get("kv").and_then(|value| value_text(value));
    let engine_gpu = engine.get("gpu").and_then(|value| value_text(value));
    let mut previews = Vec::with_capacity(models.len());
    let mut adapter_indices = Vec::new();
    for (index, model) in models.iter().enumerate() {
        let object = model.as_object().ok_or_else(|| {
            ConfigError::invalid(path, format!("models[{index}] must be an object"))
        })?;
        reject_api_keys(object, path)?;
        let entry = normalized_map(object);
        if entry.contains_key("base") {
            if entry.contains_key("model") {
                return Err(ConfigError::invalid(
                    path,
                    format!(
                        "models[{index}].model: adapter entries cannot set both model and base"
                    ),
                ));
            }
            let base_name = entry
                .get("base")
                .and_then(|value| value.as_str())
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| {
                    ConfigError::invalid(
                        path,
                        format!("models[{index}].base: must be a non-empty model alias"),
                    )
                })?
                .to_owned();
            let alias = entry
                .get("alias")
                .and_then(|value| value.as_str())
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| {
                    ConfigError::invalid(
                        path,
                        format!("models[{index}].alias: adapter entries require a non-empty alias"),
                    )
                })?
                .to_owned();
            let adapter_value = entry.get("adapter").ok_or_else(|| {
                ConfigError::invalid(
                    path,
                    format!("models[{index}].adapter: adapter entries require an adapter"),
                )
            })?;
            let adapters =
                parse_adapter_paths(adapter_value, &format!("models[{index}].adapter"), path)?;
            if let Some(key) = entry
                .keys()
                .map(String::as_str)
                .filter(|key| {
                    !matches!(*key, "alias" | "base" | "adapter") && !ADAPTER_OPTIONS.contains(key)
                })
                .min()
            {
                return Err(ConfigError::invalid(
                    path,
                    format!("models[{index}].{key}: not allowed on an adapter entry"),
                ));
            }
            adapter_indices.push(index);
            previews.push(ModelPreview {
                model: base_name.clone(),
                base: Some(base_name),
                adapters,
                alias: Some(alias),
                context: None,
                quantization: None,
                devices: None,
            });
        } else {
            let model_name = entry
                .get("model")
                .and_then(|value| value.as_str())
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| {
                    ConfigError::invalid(
                        path,
                        format!("models[{index}].model: must be a non-empty model path"),
                    )
                })?
                .to_owned();
            let adapters = match entry.get("adapter") {
                Some(adapter_value) => {
                    parse_adapter_paths(adapter_value, &format!("models[{index}].adapter"), path)?
                }
                None => Vec::new(),
            };
            let own_context = entry.get("max-context").and_then(|value| value_text(value));
            let own_kv = entry.get("kv").and_then(|value| value_text(value));
            let own_gpu = entry.get("gpu").and_then(|value| value_text(value));
            let alias = entry.get("alias").and_then(|value| value_text(value));
            previews.push(ModelPreview {
                model: model_name,
                base: None,
                adapters,
                alias,
                context: own_context.or_else(|| engine_context.clone()),
                quantization: own_kv.or_else(|| engine_kv.clone()),
                devices: own_gpu.or_else(|| engine_gpu.clone()),
            });
        }
    }
    let mut seen_aliases = HashSet::new();
    for (index, preview) in previews.iter().enumerate() {
        if let Some(alias) = preview.alias.as_deref().filter(|alias| !alias.is_empty())
            && !seen_aliases.insert(alias)
        {
            return Err(ConfigError::invalid(
                path,
                format!("models[{index}].alias: duplicate alias {alias:?}"),
            ));
        }
    }
    for index in adapter_indices {
        let base_alias = previews[index].base.as_deref().unwrap_or_default();
        let Some(candidate) = previews
            .iter()
            .find(|candidate| candidate.alias.as_deref() == Some(base_alias))
        else {
            return Err(ConfigError::invalid(
                path,
                format!("models[{index}].base: no model entry has alias {base_alias:?}"),
            ));
        };
        if candidate.base.is_some() {
            return Err(ConfigError::invalid(
                path,
                format!(
                    "models[{index}].base: {base_alias:?} is an adapter entry, not a model entry"
                ),
            ));
        }
        let (context, quantization, devices) = (
            candidate.context.clone(),
            candidate.quantization.clone(),
            candidate.devices.clone(),
        );
        previews[index].context = context;
        previews[index].quantization = quantization;
        previews[index].devices = devices;
    }
    Ok(ConfigPreview {
        path: path.to_path_buf(),
        host: server.get("host").and_then(|value| value_text(value)),
        port: server
            .get("port")
            .and_then(|value| value_text(value))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        listen_fd: server
            .get("listen-fd")
            .and_then(|value| value_text(value))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty()),
        models: previews,
    })
}

fn section<'a>(
    value: Option<&'a Value>,
    name: &str,
    path: &Path,
) -> Result<HashMap<String, &'a Value>, ConfigError> {
    match value {
        None => Ok(HashMap::new()),
        Some(Value::Object(object)) => {
            reject_api_keys(object, path)?;
            Ok(normalized_map(object))
        }
        Some(_) => Err(ConfigError::invalid(
            path,
            format!("\"{name}\" must be an object"),
        )),
    }
}

fn normalized_map(map: &Map<String, Value>) -> HashMap<String, &Value> {
    map.iter()
        .map(|(key, value)| (normalize_key(key), value))
        .collect()
}

fn normalize_key(key: &str) -> String {
    let key = key.trim().to_lowercase().replace('_', "-");
    key.strip_prefix("--").unwrap_or(&key).to_owned()
}

fn reject_api_keys(map: &Map<String, Value>, path: &Path) -> Result<(), ConfigError> {
    if map.keys().any(|key| {
        key.chars()
            .filter(char::is_ascii_alphabetic)
            .collect::<String>()
            .to_lowercase()
            .starts_with("apikey")
    }) {
        return Err(ConfigError::invalid(
            path,
            "API keys cannot be set in a Basalt config file; use a key file",
        ));
    }
    Ok(())
}

fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(boolean) => Some(boolean.to_string()),
        Value::Array(values) => values
            .iter()
            .map(value_text)
            .collect::<Option<Vec<_>>>()
            .map(|values| values.join(",")),
        Value::Null | Value::Object(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write(path: &Path, contents: impl AsRef<[u8]>) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    #[test]
    fn loads_toml_and_resolves_paths() {
        let temporary = tempdir().unwrap();
        let root = temporary.path().join("basalt");
        let app = root.join("bexe");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&app).unwrap();
        let file = app.join("bexe.toml");
        write(
            &file,
            r#"
basalt_root = ".."
basalt_exe = "bin/basalt"
default_config = "configs/main.json"
config_dir = "configs"
config_pattern = "basalt_config*.json"
api_key_file = "secrets/key.txt"
python = "python3"
terminal = "never"
"#,
        );

        let config = BexeConfig::load(&file).unwrap();
        assert_eq!(config.basalt_root, root);
        assert_eq!(config.basalt_exe, root.join("bin/basalt"));
        assert_eq!(config.default_config, root.join("configs/main.json"));
        assert_eq!(config.config_dir, root.join("configs"));
        assert_eq!(config.api_key_file, root.join("secrets/key.txt"));
        assert_eq!(config.python.as_deref(), Some("python3"));
        assert_eq!(config.terminal, TerminalMode::Never);
    }

    #[test]
    fn legacy_rex_key_still_configures_terminal_mode() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("bexe.toml");
        write(&file, "rex = \"always\"\n");
        let config = BexeConfig::load(&file).unwrap();
        assert_eq!(config.terminal, TerminalMode::Always);
    }

    #[test]
    fn rejects_unknown_toml_fields() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("bexe.toml");
        write(&file, "unknown_setting = true\n");
        assert!(BexeConfig::load(file).is_err());
    }

    #[test]
    fn update_check_mode_defaults_to_auto_and_parses_off() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("bexe.toml");
        // Omitted key keeps the default.
        write(&file, "terminal = \"auto\"\n");
        let config = BexeConfig::load(&file).unwrap();
        assert_eq!(config.update_check, UpdateCheckMode::Auto);

        // Explicit values parse, and the key is known to deny_unknown_fields.
        write(&file, "update_check = \"off\"\n");
        let config = BexeConfig::load(&file).unwrap();
        assert_eq!(config.update_check, UpdateCheckMode::Off);
        write(&file, "update_check = \"auto\"\n");
        let config = BexeConfig::load(&file).unwrap();
        assert_eq!(config.update_check, UpdateCheckMode::Auto);

        // Unknown values still fail.
        write(&file, "update_check = \"maybe\"\n");
        assert!(BexeConfig::load(&file).is_err());
        assert_eq!(BexeConfig::default().update_check, UpdateCheckMode::Auto);
    }

    #[test]
    fn discovery_handles_bom_comments_invalid_files_and_totals() {
        let temporary = tempdir().unwrap();
        let root = temporary.path().join("config dir");
        fs::create_dir_all(&root).unwrap();
        let valid = root.join("basalt_config.valid config.json");
        write(
            &valid,
            b"\xef\xbb\xbf// header\n{\n  \"version\": 2,\n  \"server\": {\"host\": \"0.0.0.0\", \"port\": 9000},\n  \"engine\": {\"max-context\": 8192, \"kv\": \"fp16\", \"gpu\": \"0\"},\n  \"models\": [{\n    \"model\": \"models/my model.basalt\",\n    \"alias\": \"https://example.test/a//b\",\n    \"max_context\": 16384,\n    \"kv\": \"int8\",\n    \"gpu\": [0, 1]\n  }] // end\n}\n",
        );
        write(&root.join("basalt_config.bad.json"), "{ not json");
        for name in [
            "basalt_config.first.totals.json",
            "basalt_config.totals.second.json",
            "basalt_config.totals.json",
        ] {
            write(&root.join(name), "{}");
        }
        write(&root.join("other.json"), "{}");

        let config = BexeConfig {
            config_dir: root.clone(),
            ..BexeConfig::default()
        };
        let entries = discover(&config).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| !is_totals_file(entry.path())));
        let preview = entries
            .iter()
            .find_map(DiscoveredConfig::preview)
            .expect("valid preview");
        assert_eq!(preview.path, valid);
        assert_eq!(preview.host.as_deref(), Some("0.0.0.0"));
        assert_eq!(preview.port.as_deref(), Some("9000"));
        assert_eq!(preview.models.len(), 1);
        let model = &preview.models[0];
        assert_eq!(model.model, "models/my model.basalt");
        assert_eq!(model.alias.as_deref(), Some("https://example.test/a//b"));
        assert_eq!(model.context.as_deref(), Some("16384"));
        assert_eq!(model.quantization.as_deref(), Some("int8"));
        assert_eq!(model.devices.as_deref(), Some("0,1"));
        assert!(entries.iter().any(|entry| entry.error().is_some()));
    }

    #[test]
    fn previews_adapter_entries_with_a_base() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.adapters.json");
        write(
            &file,
            r#"{
              "version": 2,
              "models": [
                { "alias": "Qwen4", "model": "models/qwen4.basalt" },
                { "alias": "Qwen4-pi", "base": "Qwen4", "adapter": "loras/pi/adapter_model.safetensors" }
              ]
            }"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models.len(), 2);
        assert_eq!(preview.models[0].alias.as_deref(), Some("Qwen4"));
        assert_eq!(preview.models[0].base, None);
        assert!(preview.models[0].adapters.is_empty());
        let adapted = &preview.models[1];
        assert_eq!(adapted.alias.as_deref(), Some("Qwen4-pi"));
        assert_eq!(adapted.base.as_deref(), Some("Qwen4"));
        assert_eq!(adapted.model, "Qwen4");
        assert_eq!(
            adapted.adapters,
            vec!["loras/pi/adapter_model.safetensors".to_owned()]
        );
    }

    #[test]
    fn adapter_inherits_base_settings_including_engine_and_forward_ref() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.adapter_inherit.json");
        write(
            &file,
            r#"{
              "version": 2,
              "engine": { "max-context": 4096, "kv": "f16", "gpu": [0] },
              "models": [
                {
                  "alias": "Qwen4-pi",
                  "base": "Qwen4",
                  "adapter": "loras/pi/adapter_model.safetensors"
                },
                {
                  "alias": "Qwen4",
                  "model": "models/qwen4.basalt",
                  "max-context": 16384,
                  "gpu": [0, 1]
                }
              ]
            }"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models.len(), 2);
        let adapted = &preview.models[0];
        assert_eq!(
            adapted.adapters,
            vec!["loras/pi/adapter_model.safetensors".to_owned()]
        );
        assert_eq!(adapted.context.as_deref(), Some("16384"));
        assert_eq!(adapted.quantization.as_deref(), Some("f16"));
        assert_eq!(adapted.devices.as_deref(), Some("0,1"));
    }

    #[test]
    fn adapter_allows_sampling_and_thinking_options() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.adapter_opts.json");
        write(
            &file,
            r#"{
              "version": 2,
              "models": [
                { "alias": "Qwen4", "model": "models/qwen4.basalt" },
                {
                  "alias": "Qwen4-pi",
                  "base": "Qwen4",
                  "adapter": "loras/pi.safetensors",
                  "temperature": 0.7,
                  "reasoning-effort": "high",
                  "fit-max-tokens": true
                }
              ]
            }"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models[1].alias.as_deref(), Some("Qwen4-pi"));
    }

    #[test]
    fn adapter_rejects_disallowed_engine_keys() {
        for key in ["kv", "gpu", "max-context", "max-running"] {
            let temporary = tempdir().unwrap();
            let file = temporary.path().join("basalt_config.json");
            write(
                &file,
                format!(
                    r#"{{
                      "version": 2,
                      "models": [
                        {{ "alias": "A", "model": "m.basalt" }},
                        {{ "alias": "B", "base": "A", "adapter": "a", "{key}": 1 }}
                      ]
                    }}"#
                ),
            );
            let error = read_basalt_config(&file).unwrap_err().to_string();
            assert!(
                error.contains("models[1]") && error.contains(key),
                "key={key} error={error}"
            );
        }
    }

    #[test]
    fn differential_adapter_validation_cases() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.json");

        // 1. Valid basic adapter
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"A","adapter":"a"}]}"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models[1].adapters, vec!["a".to_owned()]);

        // 2. Disallowed "kv": "int8"
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"A","adapter":"a","kv":"int8"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[1].kv"), "{err}");

        // 3. Unknown "base": "Z"
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"Z","adapter":"a"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[1].base"), "{err}");

        // 4. "model": "" with "base"
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"A","model":"","adapter":"a"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[1].model"), "{err}");

        // 5. "model": "x" with "base"
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"A","model":"x","adapter":"a"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(
            err.contains("models[1].model") && err.contains("cannot set both model and base"),
            "{err}"
        );

        // 6. {"alias":"B","model":"m.basalt","base":""}
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"B","model":"m.basalt","base":""}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[0].model"), "{err}");

        // 7. {"model":""}
        write(&file, r#"{"version":2,"models":[{"model":""}]}"#);
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[0].model"), "{err}");

        // 8. adapter: []
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"A","adapter":[]}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[1].adapter"), "{err}");

        // 9. adapter: [{"file":"a"}]
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"A","adapter":[{"file":"a"}]}]}"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models[1].adapters, vec!["a".to_owned()]);

        // 10. missing adapter
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"B","base":"A"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[1].adapter"), "{err}");

        // 11. missing alias
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"base":"A","adapter":"a"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[1].alias"), "{err}");

        // 12. duplicate alias
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m.basalt"},{"alias":"A","base":"A","adapter":"a"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[1].alias"), "{err}");
    }

    #[test]
    fn duplicate_base_model_aliases_are_rejected_and_omitted_or_distinct_allowed() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.json");

        // Duplicate explicit alias across two base models
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m1.basalt"},{"alias":"A","model":"m2.basalt"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(
            err.contains("models[1].alias") && err.contains("duplicate alias"),
            "{err}"
        );

        // Duplicate whitespace-only alias across two base models (matches Basalt's `if m[0].alias`)
        write(
            &file,
            r#"{"version":2,"models":[{"alias":" ","model":"m1.basalt"},{"alias":" ","model":"m2.basalt"}]}"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(
            err.contains("models[1].alias") && err.contains("duplicate alias"),
            "{err}"
        );

        // Two base models with empty-string alias are treated as unset, matching Basalt
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"","model":"m1.basalt"},{"alias":"","model":"m2.basalt"}]}"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models.len(), 2);

        // Two base models without aliases are still accepted
        write(
            &file,
            r#"{"version":2,"models":[{"model":"m1.basalt"},{"model":"m2.basalt"}]}"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models.len(), 2);
        assert!(preview.models[0].alias.is_none());
        assert!(preview.models[1].alias.is_none());

        // Two base models with distinct explicit aliases are still accepted
        write(
            &file,
            r#"{"version":2,"models":[{"alias":"A","model":"m1.basalt"},{"alias":"B","model":"m2.basalt"}]}"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.models.len(), 2);
        assert_eq!(preview.models[0].alias.as_deref(), Some("A"));
        assert_eq!(preview.models[1].alias.as_deref(), Some("B"));
    }

    #[test]
    fn adapter_edge_cases_and_server_port_trimming() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.json");

        // Base pointing to another adapter
        write(
            &file,
            r#"{
              "version": 2,
              "models": [
                {"alias":"A","model":"m.basalt"},
                {"alias":"B","base":"A","adapter":"a"},
                {"alias":"C","base":"B","adapter":"b"}
              ]
            }"#,
        );
        let err = read_basalt_config(&file).unwrap_err().to_string();
        assert!(err.contains("models[2].base"), "{err}");

        // Mixed adapter list (string + object) and trimmed port + listen-fd
        write(
            &file,
            r#"{
              "version": 2,
              "server": {"port": " 9000 ", "listen-fd": " 3 "},
              "models": [
                {"alias":"A","model":"m.basalt"},
                {"alias":"B","base":"A","adapter":["a", {"file":"b.gguf","scale":0.8,"layers":[0,3],"mode":"project","decode-only":false}]}
              ]
            }"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(preview.port.as_deref(), Some("9000"));
        assert_eq!(preview.listen_fd.as_deref(), Some("3"));
        assert_eq!(
            preview.models[1].adapters,
            vec!["a".to_owned(), "b.gguf".to_owned()]
        );

        // Model entry with model + adapter without base
        write(
            &file,
            r#"{"version":2,"models":[{"model":"m.basalt","adapter":["a",{"file":"b"}]}]}"#,
        );
        let preview = read_basalt_config(&file).unwrap();
        assert_eq!(
            preview.models[0].adapters,
            vec!["a".to_owned(), "b".to_owned()]
        );

        // Invalid adapter item cases
        for (label, adapter_json) in [
            (
                "decode-only mismatch",
                r#"[{"file":"a","decode-only":true},{"file":"b"}]"#,
            ),
            ("zero scale", r#"{"file":"a","scale":0}"#),
            ("bool scale", r#"{"file":"a","scale":true}"#),
            ("string scale", r#"{"file":"a","scale":"1.0"}"#),
            ("reversed layers", r#"{"file":"a","layers":[4,2]}"#),
            ("float layers", r#"{"file":"a","layers":[0.0,2]}"#),
            ("bool layers", r#"{"file":"a","layers":[false,true]}"#),
            ("bad mode", r#"{"file":"a","mode":"mul"}"#),
            ("comma name", r#""foo,name=bar""#),
            ("comma scale", r#""foo,scale=1""#),
            ("comma layers", r#""foo,layers=0-1""#),
            ("comma mode", r#""foo,mode=add""#),
            ("comma decode-only", r#""foo,decode-only=1""#),
            ("unknown key", r#"{"file":"a","bogus":1}"#),
            ("newline file", r#""foo\nbar""#),
            ("null adapter", "null"),
        ] {
            write(
                &file,
                format!(
                    r#"{{"version":2,"models":[{{"model":"m.basalt","adapter":{adapter_json}}}]}}"#
                ),
            );
            let err = read_basalt_config(&file).unwrap_err().to_string();
            assert!(
                err.contains("models[0].adapter"),
                "case={label} error={err}"
            );
        }
    }

    #[test]
    fn rejects_entry_with_both_model_and_base() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.both.json");
        write(
            &file,
            r#"{
              "version": 2,
              "models": [
                {
                  "alias": "Bad",
                  "model": "models/qwen4.basalt",
                  "base": "Qwen4"
                }
              ]
            }"#,
        );
        let error = read_basalt_config(&file).unwrap_err().to_string();
        assert!(error.contains("cannot set both model and base"), "{error}");
    }

    #[test]
    fn api_key_errors_do_not_disclose_the_value() {
        let temporary = tempdir().unwrap();
        let file = temporary.path().join("basalt_config.json");
        write(
            &file,
            r#"{"version":2,"server":{"api-key":"do-not-disclose"},"models":[{"model":"m.basalt"}]}"#,
        );
        let error = read_basalt_config(&file).unwrap_err().to_string();
        assert!(!error.contains("do-not-disclose"));
        assert!(error.contains("API keys cannot be set"));
    }

    #[test]
    fn discovery_sorts_default_first_then_stem_case_insensitively() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        for name in [
            "basalt_config.qwen4.json",
            "basalt_config.muse.prev.json",
            "basalt_config.Muse.json",
            "basalt_config.mistral5.512.json",
            "basalt_config.mistral5.json",
            "basalt_config.inkling2mini.json",
            "basalt_config.json",
        ] {
            let content = if name == "basalt_config.json" {
                "{ invalid"
            } else {
                r#"{"version":2,"models":[{"model":"m.basalt"}]}"#
            };
            write(&root.join(name), content);
        }

        let config = BexeConfig {
            config_dir: root.to_path_buf(),
            ..BexeConfig::default()
        };
        let names = |entries: Vec<DiscoveredConfig>| {
            entries
                .into_iter()
                .map(|entry| {
                    entry
                        .path()
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>()
        };

        let entries = discover(&config).unwrap();
        assert!(entries[0].error().is_some());
        assert_eq!(
            names(entries),
            vec![
                "basalt_config.json",
                "basalt_config.inkling2mini.json",
                "basalt_config.mistral5.json",
                "basalt_config.mistral5.512.json",
                "basalt_config.Muse.json",
                "basalt_config.muse.prev.json",
                "basalt_config.qwen4.json",
            ]
        );

        let custom_default = BexeConfig {
            config_dir: root.to_path_buf(),
            default_config: root.join("basalt_config.qwen4.json"),
            ..BexeConfig::default()
        };
        let entries = discover(&custom_default).unwrap();
        assert_eq!(
            names(entries),
            vec![
                "basalt_config.json",
                "basalt_config.qwen4.json",
                "basalt_config.inkling2mini.json",
                "basalt_config.mistral5.json",
                "basalt_config.mistral5.512.json",
                "basalt_config.Muse.json",
                "basalt_config.muse.prev.json",
            ]
        );

        // When basalt_config.json is absent, the configured default sorts first.
        fs::remove_file(root.join("basalt_config.json")).unwrap();
        let entries = discover(&custom_default).unwrap();
        assert_eq!(
            names(entries),
            vec![
                "basalt_config.qwen4.json",
                "basalt_config.inkling2mini.json",
                "basalt_config.mistral5.json",
                "basalt_config.mistral5.512.json",
                "basalt_config.Muse.json",
                "basalt_config.muse.prev.json",
            ]
        );
    }

    #[test]
    fn totals_detection_uses_name_positions() {
        assert!(is_totals_file(Path::new("basalt_config.model.totals.json")));
        assert!(is_totals_file(Path::new("basalt_config.totals.model.json")));
        assert!(is_totals_file(Path::new("basalt_config.totals.json")));
        assert!(!is_totals_file(Path::new("basalt_config.model.json")));
        assert!(!is_totals_file(Path::new("basalt_config.totalsmith.json")));

        let temporary = tempdir().unwrap();
        let root = temporary.path();
        write(
            &root.join("basalt_config.prev.json"),
            r#"{"version":2,"models":[{"model":"m.basalt"}]}"#,
        );
        let config = BexeConfig {
            config_dir: root.to_path_buf(),
            ..BexeConfig::default()
        };
        let entries = discover(&config).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].path().ends_with("basalt_config.prev.json"));
    }

    #[test]
    fn has_basalt_executable_checks_platform_binary() {
        let temporary = tempdir().unwrap();
        let root = temporary.path();
        assert!(!has_basalt_executable(root));

        let exe = root.join(if cfg!(windows) {
            "bin/basalt.exe"
        } else {
            "bin/basalt"
        });
        write(&exe, b"");
        assert!(has_basalt_executable(root));

        // A directory at the binary path does not count as an executable file.
        let dir_root = tempdir().unwrap();
        fs::create_dir_all(dir_root.path().join(if cfg!(windows) {
            "bin/basalt.exe"
        } else {
            "bin/basalt"
        }))
        .unwrap();
        assert!(!has_basalt_executable(dir_root.path()));
    }

    #[test]
    fn for_basalt_root_resolves_default_paths_against_root() {
        let temporary = tempdir().unwrap();
        let root = temporary.path().join("basalt root");
        fs::create_dir_all(&root).unwrap();
        let config = BexeConfig::for_basalt_root(&root);
        let expected_exe = if cfg!(windows) {
            "bin/basalt.exe"
        } else {
            "bin/basalt"
        };
        assert_eq!(config.basalt_root, root);
        assert_eq!(config.basalt_exe, root.join(expected_exe));
        assert_eq!(config.default_config, root.join("basalt_config.json"));
        assert_eq!(config.config_dir, root);
        assert_eq!(config.config_pattern, "basalt_config*.json");
        assert_eq!(config.api_key_file, root.join(".api-key"));
        assert_eq!(config.python, None);
        assert_eq!(config.terminal, TerminalMode::Auto);
    }

    #[test]
    fn missing_config_error_formats_searched_paths() {
        let empty = ConfigError::MissingConfig { searched: vec![] }.to_string();
        assert!(empty.contains("checked no default paths"));
        assert!(empty.contains("bexe init"));

        let listed = ConfigError::MissingConfig {
            searched: vec![PathBuf::from("/a/bexe.toml"), PathBuf::from("/b/bexe.toml")],
        }
        .to_string();
        assert!(listed.contains("checked /a/bexe.toml, /b/bexe.toml"));
    }
}
