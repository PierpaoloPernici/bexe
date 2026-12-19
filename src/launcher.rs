//! Basalt process construction and direct local launches.

use crate::config::{BexeConfig, ConfigPreview};
use std::ffi::OsString;
use std::process::{Command, ExitStatus};

/// Builds the Basalt command without reading the API key file. Forwarded
/// arguments are appended unchanged.
pub fn command(config: &BexeConfig, preview: &ConfigPreview, forwarded: &[OsString]) -> Command {
    let mut command = Command::new(&config.basalt_exe);
    command.current_dir(&config.basalt_root);
    command.arg("serve");
    if let Some(python) = &config.python {
        command.arg("--python").arg(python);
    }
    command
        .arg("--api-key-file")
        .arg(&config.api_key_file)
        .arg("--config")
        .arg(&preview.path)
        .args(forwarded);
    command
}

/// Runs Basalt in the current terminal and waits for it. Terminal restoration
/// is the caller's responsibility when launching from the picker.
pub fn launch(
    config: &BexeConfig,
    preview: &ConfigPreview,
    forwarded: &[OsString],
) -> std::io::Result<ExitStatus> {
    command(config, preview, forwarded).status()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RexMode;
    use std::path::{Path, PathBuf};

    fn config() -> BexeConfig {
        BexeConfig {
            basalt_root: PathBuf::from("/tmp/basalt root"),
            basalt_exe: PathBuf::from("/tmp/basalt root/bin/basalt"),
            default_config: PathBuf::from("basalt_config.json"),
            config_dir: PathBuf::from("."),
            config_pattern: String::from("basalt_config*.json"),
            api_key_file: PathBuf::from("/tmp/basalt root/.api-key"),
            python: Some("python3".to_owned()),
            rex: RexMode::Auto,
        }
    }

    fn preview() -> ConfigPreview {
        ConfigPreview {
            path: PathBuf::from("/tmp/basalt root/config with spaces.json"),
            host: None,
            port: None,
            models: Vec::new(),
        }
    }

    #[test]
    fn example_leaves_python_selection_to_basalt() {
        let config: BexeConfig = toml::from_str(include_str!("../bexe.example.toml")).unwrap();
        assert!(
            !command(&config, &preview(), &[])
                .get_args()
                .any(|arg| arg == "--python")
        );
    }

    #[test]
    fn command_preserves_paths_and_forwarded_arguments() {
        let forwarded = vec![
            OsString::from("--port"),
            OsString::from("9000"),
            OsString::from("--"),
            OsString::from("literal value"),
        ];
        let command = command(&config(), &preview(), &forwarded);
        assert_eq!(
            command.get_program(),
            Path::new("/tmp/basalt root/bin/basalt")
        );
        assert_eq!(
            command.get_current_dir(),
            Some(Path::new("/tmp/basalt root"))
        );
        let arguments: Vec<OsString> = command.get_args().map(OsString::from).collect();
        assert_eq!(
            arguments,
            vec![
                OsString::from("serve"),
                OsString::from("--python"),
                OsString::from("python3"),
                OsString::from("--api-key-file"),
                OsString::from("/tmp/basalt root/.api-key"),
                OsString::from("--config"),
                OsString::from("/tmp/basalt root/config with spaces.json"),
                OsString::from("--port"),
                OsString::from("9000"),
                OsString::from("--"),
                OsString::from("literal value"),
            ]
        );
    }
}
