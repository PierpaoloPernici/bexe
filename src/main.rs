use bexe::config::{
    BexeConfig, ConfigError, DiscoveredConfig, discover, has_basalt_executable, read_basalt_config,
};
use bexe::integration::terminal::{TerminalEnv, TerminalReporter};
use bexe::launcher;
use bexe::models::api_key_configured;
use bexe::platform;
use bexe::tui;
use clap::{Parser, Subcommand, ValueEnum};
use std::error::Error;
use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum)]
enum CliCrystalMode {
    #[default]
    Auto,
    Large,
    Compact,
    Glyph,
}

impl From<CliCrystalMode> for tui::CrystalMode {
    fn from(value: CliCrystalMode) -> Self {
        match value {
            CliCrystalMode::Auto => Self::Auto,
            CliCrystalMode::Large => Self::Large,
            CliCrystalMode::Compact => Self::Compact,
            CliCrystalMode::Glyph => Self::Glyph,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "bexe",
    version,
    about = "Launch and monitor Basalt configurations"
)]
struct Cli {
    /// Bexe TOML configuration file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// Disable Home animations while retaining telemetry updates.
    #[arg(long, global = true)]
    no_animations: bool,

    /// Use ASCII characters for the Home matrix.
    #[arg(long, global = true)]
    ascii: bool,

    /// Rendering mode for the Home crystal matrix.
    #[arg(long, global = true, value_enum, default_value_t = CliCrystalMode::Auto)]
    crystal_mode: CliCrystalMode,

    /// Disable the background release update check.
    #[arg(long, global = true)]
    no_update_check: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List discovered Basalt configurations.
    List,
    /// Launch a specific Basalt configuration directly.
    Run {
        /// Basalt configuration JSON file.
        #[arg(value_name = "CONFIG")]
        basalt_config: PathBuf,
        /// Extra arguments forwarded unchanged to `basalt serve`.
        #[arg(last = true)]
        forwarded: Vec<OsString>,
    },
    /// Check for a newer Bexe release.
    CheckUpdate {
        /// Emit the result as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a bexe.toml configuration file.
    Init {
        /// Path to the Basalt root directory (containing bin/basalt).
        #[arg(long)]
        basalt_root: Option<PathBuf>,
        /// Write ./bexe.toml in the current directory instead of the user config directory.
        #[arg(long)]
        local: bool,
        /// Overwrite an existing bexe.toml file.
        #[arg(long)]
        force: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("bexe: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn Error>> {
    let display = tui::DisplayOptions {
        ascii: cli.ascii,
        no_animations: cli.no_animations,
        crystal_mode: cli.crystal_mode.into(),
        no_update_check: cli.no_update_check,
    };
    match cli.command {
        Some(Command::CheckUpdate { json }) => check_update(json),
        Some(Command::List) => {
            list(cli.config)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Run {
            basalt_config,
            forwarded,
        }) => run_direct(cli.config, basalt_config, forwarded, display),
        Some(Command::Init {
            basalt_root,
            local,
            force,
        }) => {
            init(basalt_root, local, force)?;
            Ok(ExitCode::SUCCESS)
        }
        None => interactive(cli.config, display),
    }
}

fn interactive(
    config_path: Option<PathBuf>,
    display: tui::DisplayOptions,
) -> Result<ExitCode, Box<dyn Error>> {
    let (config, entries) = load(config_path)?;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        print_entries(&entries);
        return Ok(ExitCode::SUCCESS);
    }
    let mut reports = TerminalReporter::new(config.terminal, TerminalEnv::from_process());
    tui::run_with_display(&config, entries, &mut reports, display)?;
    Ok(ExitCode::SUCCESS)
}

fn run_direct(
    bexe_config_path: Option<PathBuf>,
    basalt_config: PathBuf,
    forwarded: Vec<OsString>,
    display: tui::DisplayOptions,
) -> Result<ExitCode, Box<dyn Error>> {
    let config = load_config(bexe_config_path)?;
    let resolved = resolve_basalt_config(&config, &basalt_config);
    let preview = read_basalt_config(&resolved)?;
    let mut reports = TerminalReporter::new(config.terminal, TerminalEnv::from_process());
    let code = if io::stdin().is_terminal() && io::stdout().is_terminal() {
        tui::run_session_with_display(&config, &preview, &forwarded, &mut reports, display)?
    } else {
        let shutdown = platform::Shutdown::new()?;
        launcher::run_plain(&config, &preview, &forwarded, &shutdown, &mut reports)?
    };
    Ok(platform::to_process_exit_code(code))
}

/// Manual release check: config-free, bypasses the cache read, exits 0 for
/// both up-to-date and update-available and 1 only on check/parse errors.
fn check_update(json: bool) -> Result<ExitCode, Box<dyn Error>> {
    match bexe::update_check::check_now() {
        Ok(report) => {
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else if report.update_available {
                println!("Update available: {} -> {}", report.current, report.latest);
            } else {
                println!(
                    "Bexe {} is up to date (latest {}).",
                    report.current, report.latest
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => {
            eprintln!("bexe: {error}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn list(config_path: Option<PathBuf>) -> Result<(), ConfigError> {
    let (_, entries) = load(config_path)?;
    print_entries(&entries);
    Ok(())
}

fn load_config(config_path: Option<PathBuf>) -> Result<BexeConfig, ConfigError> {
    if let Some(path) = config_path {
        return BexeConfig::load(path);
    }
    let cwd = std::env::current_dir().map_err(|source| ConfigError::Read {
        path: ".".to_owned(),
        source,
    })?;
    resolve_config(&cwd, platform::user_config_path())
}

fn resolve_config(cwd: &Path, user_config: Option<PathBuf>) -> Result<BexeConfig, ConfigError> {
    let mut searched = vec![cwd.join("bexe.toml"), cwd.join("bexe").join("bexe.toml")];
    if let Some(user_path) = user_config {
        searched.push(user_path);
    }
    for candidate in &searched {
        if candidate.is_file() {
            return BexeConfig::load(candidate);
        }
    }
    if has_basalt_executable(cwd) {
        return Ok(BexeConfig::for_basalt_root(cwd));
    }
    Err(ConfigError::MissingConfig { searched })
}

fn init(basalt_root: Option<PathBuf>, local: bool, force: bool) -> Result<(), Box<dyn Error>> {
    let cwd = std::env::current_dir()?;
    let target = init_target_path(&cwd, local, platform::user_config_path());
    let interactive = io::stdin().is_terminal() && io::stdout().is_terminal();
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout();
    init_config_at(
        &cwd,
        &target,
        basalt_root,
        force,
        interactive,
        &mut stdin,
        &mut stdout,
    )?;
    Ok(())
}

fn init_target_path(cwd: &Path, local: bool, user_config: Option<PathBuf>) -> PathBuf {
    if local {
        cwd.join("bexe.toml")
    } else {
        user_config.unwrap_or_else(|| cwd.join("bexe.toml"))
    }
}

fn detect_basalt_root(cwd: &Path) -> Option<PathBuf> {
    [cwd.to_path_buf(), cwd.join(".."), cwd.join("../basalt")]
        .into_iter()
        .find(|candidate| has_basalt_executable(candidate))
}

fn init_config_at(
    cwd: &Path,
    target: &Path,
    basalt_root: Option<PathBuf>,
    force: bool,
    interactive: bool,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<BexeConfig, Box<dyn Error>> {
    if target.exists() && !force {
        return Err(format!(
            "{} already exists; pass --force to overwrite",
            target.display()
        )
        .into());
    }

    let chosen_root = match basalt_root {
        Some(path) => path,
        None => {
            let detected = detect_basalt_root(cwd);
            if !interactive {
                return Err(
                    "Basalt root is required in non-interactive mode; pass --basalt-root <path>"
                        .into(),
                );
            }
            match &detected {
                Some(path) => write!(output, "Path to Basalt root [{}]: ", path.display())?,
                None => write!(output, "Path to Basalt root: ")?,
            }
            output.flush()?;
            let mut line = String::new();
            input.read_line(&mut line)?;
            let trimmed = line.trim();
            if trimmed.is_empty() {
                detected.ok_or("Basalt root is required; pass --basalt-root <path>")?
            } else {
                PathBuf::from(trimmed)
            }
        }
    };

    let rooted = if chosen_root.is_absolute() {
        chosen_root
    } else {
        cwd.join(chosen_root)
    };
    let abs_root = std::path::absolute(&rooted).unwrap_or(rooted);
    let quoted_root = serde_json::to_string(abs_root.to_string_lossy().as_ref())?;
    let contents = format!(
        "\
# Bexe configuration. Paths below (other than basalt_root) are relative to basalt_root.\n\
basalt_root = {quoted_root}\n\
\n\
# Leave basalt_exe unset to use bin/basalt on Unix or bin/basalt.exe on Windows.\n\
# basalt_exe = \"bin/basalt\"\n\
config_dir = \".\"\n\
config_pattern = \"basalt_config*.json\"\n\
api_key_file = \".api-key\"\n\
\n\
# Basalt selects its own Python environment unless overridden.\n\
# python = \"python3\"\n\
# Terminal status reporting (Rex and Orca): auto, always or never.\n\
terminal = \"auto\"\n\
# Background release update check: auto or off. BEXE_NO_UPDATE_CHECK=1 and\n\
# --no-update-check also disable it.\n\
# update_check = \"auto\"\n"
    );

    if let Some(parent) = target.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(target, contents)?;

    let loaded = BexeConfig::load(target)?;
    write_preflight_summary(target, &loaded, output)?;
    Ok(loaded)
}

fn write_preflight_summary(
    target: &Path,
    config: &BexeConfig,
    output: &mut impl Write,
) -> io::Result<()> {
    writeln!(output, "Created {}", target.display())?;
    if config.basalt_exe.is_file() {
        writeln!(output, "  basalt_exe: ok ({})", config.basalt_exe.display())?;
    } else {
        writeln!(
            output,
            "  basalt_exe: warning - missing at {}",
            config.basalt_exe.display()
        )?;
    }
    match discover(config) {
        Ok(entries) => {
            if entries.is_empty() {
                writeln!(
                    output,
                    "  configs: warning - 0 files matching {} in {}",
                    config.config_pattern,
                    config.config_dir.display()
                )?;
            } else {
                let valid = entries.iter().filter(|e| e.preview().is_some()).count();
                let invalid = entries.len() - valid;
                if invalid == 0 {
                    writeln!(output, "  configs: ok ({} found)", entries.len())?;
                } else {
                    writeln!(
                        output,
                        "  configs: ok ({} found: {valid} valid, {invalid} invalid)",
                        entries.len()
                    )?;
                }
            }
        }
        Err(error) => {
            writeln!(output, "  configs: warning - failed to discover ({error})")?;
        }
    }
    // A key is optional: without one Basalt runs without authentication.
    if !config.api_key_file.is_file() {
        #[cfg(unix)]
        writeln!(
            output,
            "  api_key_file: no key file at {}; server will run without authentication (optional: put a key on the first line, chmod 600)",
            config.api_key_file.display()
        )?;
        #[cfg(not(unix))]
        writeln!(
            output,
            "  api_key_file: no key file at {}; server will run without authentication (optional: put a key on the first line)",
            config.api_key_file.display()
        )?;
    } else if !api_key_configured(&config.api_key_file) {
        writeln!(
            output,
            "  api_key_file: empty at {}; server will run without authentication",
            config.api_key_file.display()
        )?;
    } else {
        writeln!(
            output,
            "  api_key_file: ok ({})",
            config.api_key_file.display()
        )?;
    }
    writeln!(
        output,
        "Run 'bexe' to open the picker or 'bexe list' to inspect configurations."
    )?;
    Ok(())
}

fn load(config_path: Option<PathBuf>) -> Result<(BexeConfig, Vec<DiscoveredConfig>), ConfigError> {
    let config = load_config(config_path)?;
    let entries = discover(&config)?;
    Ok((config, entries))
}

fn resolve_basalt_config(config: &BexeConfig, path: &Path) -> PathBuf {
    if path.is_absolute() || path.is_file() {
        return std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    }
    let in_config_dir = config.config_dir.join(path);
    if in_config_dir.is_file() {
        return in_config_dir;
    }
    let in_root = config.basalt_root.join(path);
    if in_root.is_file() {
        return in_root;
    }
    in_root
}

fn print_entries(entries: &[DiscoveredConfig]) {
    for entry in entries {
        if let Some(preview) = entry.preview() {
            println!("{}", entry.path().display());
            if let Some(fd) = &preview.listen_fd {
                println!("  listen-fd={fd} models={}", preview.models.len());
            } else {
                println!(
                    "  host={} port={} models={}",
                    available(&preview.host),
                    available(&preview.port),
                    preview.models.len()
                );
            }
            for model in &preview.models {
                let target = if let Some(base) = &model.base {
                    format!("{base} (adapter)")
                } else {
                    model.model.clone()
                };
                if model.adapters.is_empty() {
                    println!(
                        "  - {} | model={} | context={} | kv={} | gpu={}",
                        model.alias.as_deref().unwrap_or(model.model.as_str()),
                        target,
                        available(&model.context),
                        available(&model.quantization),
                        available(&model.devices)
                    );
                } else {
                    println!(
                        "  - {} | model={} | adapter={} | context={} | kv={} | gpu={}",
                        model.alias.as_deref().unwrap_or(model.model.as_str()),
                        target,
                        model.adapters.join(","),
                        available(&model.context),
                        available(&model.quantization),
                        available(&model.devices)
                    );
                }
            }
        } else {
            eprintln!(
                "invalid {} {}",
                entry.path().display(),
                entry.error().unwrap_or("unknown error")
            );
        }
    }
}

fn available(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_interactive_list_and_run_with_forwarded_args() {
        let cli = Cli::try_parse_from(["bexe"]).unwrap();
        assert!(cli.command.is_none());

        let cli = Cli::try_parse_from(["bexe", "list"]).unwrap();
        assert!(matches!(cli.command, Some(Command::List)));

        let cli = Cli::try_parse_from(["bexe", "run", "basalt_config.json"]).unwrap();
        let Some(Command::Run {
            basalt_config,
            forwarded,
        }) = cli.command
        else {
            panic!("expected run subcommand");
        };
        assert_eq!(basalt_config, PathBuf::from("basalt_config.json"));
        assert!(forwarded.is_empty());

        let cli = Cli::try_parse_from([
            "bexe",
            "--config",
            "custom/bexe.toml",
            "run",
            "my config.json",
            "--",
            "--port",
            "9000",
            "--config",
            "other.json",
        ])
        .unwrap();
        assert_eq!(cli.config, Some(PathBuf::from("custom/bexe.toml")));
        let Some(Command::Run {
            basalt_config,
            forwarded,
        }) = cli.command
        else {
            panic!("expected run subcommand");
        };
        assert_eq!(basalt_config, PathBuf::from("my config.json"));
        assert_eq!(
            forwarded,
            vec![
                OsString::from("--port"),
                OsString::from("9000"),
                OsString::from("--config"),
                OsString::from("other.json"),
            ]
        );
    }

    #[test]
    fn display_flags_stop_at_the_forwarding_boundary() {
        let picker = Cli::try_parse_from(["bexe", "--no-animations", "--ascii"]).unwrap();
        assert!(picker.ascii && picker.no_animations);
        let direct = Cli::try_parse_from([
            "bexe",
            "run",
            "model.json",
            "--no-animations",
            "--",
            "--ascii",
            "--no-animations",
        ])
        .unwrap();
        assert!(direct.no_animations && !direct.ascii);
        let Some(Command::Run { forwarded, .. }) = direct.command else {
            panic!("expected run");
        };
        assert_eq!(forwarded, ["--ascii", "--no-animations"]);
    }

    #[test]
    fn parses_init_subcommand_flags() {
        let cli = Cli::try_parse_from(["bexe", "init"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Init {
                basalt_root: None,
                local: false,
                force: false,
            })
        ));

        let cli = Cli::try_parse_from([
            "bexe",
            "init",
            "--basalt-root",
            "/opt/basalt",
            "--local",
            "--force",
        ])
        .unwrap();
        let Some(Command::Init {
            basalt_root,
            local,
            force,
        }) = cli.command
        else {
            panic!("expected init subcommand");
        };
        assert_eq!(basalt_root, Some(PathBuf::from("/opt/basalt")));
        assert!(local);
        assert!(force);
    }

    fn write_file(path: &Path, contents: impl AsRef<[u8]>) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    fn basalt_exe_rel() -> &'static str {
        if cfg!(windows) {
            "bin/basalt.exe"
        } else {
            "bin/basalt"
        }
    }

    #[test]
    fn cascading_config_resolution_follows_precedence_and_zero_config() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("workspace");
        fs::create_dir_all(&cwd).unwrap();

        let explicit_dir = temp.path().join("explicit_root");
        let explicit_cfg = temp.path().join("explicit.toml");
        write_file(
            &explicit_cfg,
            format!(
                "basalt_root = {}\n",
                serde_json::to_string(explicit_dir.to_string_lossy().as_ref()).unwrap()
            ),
        );

        let global_dir = temp.path().join("global_root");
        let global_cfg = temp.path().join("user/bexe/bexe.toml");
        write_file(
            &global_cfg,
            format!(
                "basalt_root = {}\n",
                serde_json::to_string(global_dir.to_string_lossy().as_ref()).unwrap()
            ),
        );

        let nested_dir = temp.path().join("nested_root");
        let nested_cfg = cwd.join("bexe/bexe.toml");

        let local_dir = temp.path().join("local_root");
        let local_cfg = cwd.join("bexe.toml");

        // 1. Explicit --config wins over everything else.
        let loaded = load_config(Some(explicit_cfg.clone())).unwrap();
        assert_eq!(loaded.basalt_root, explicit_dir);

        // 2. Global user config is used when no local/nested config exists (even if cwd has bin/basalt).
        write_file(&cwd.join(basalt_exe_rel()), b"");
        let loaded = resolve_config(&cwd, Some(global_cfg.clone())).unwrap();
        assert_eq!(loaded.basalt_root, global_dir);

        // 3. Nested <cwd>/bexe/bexe.toml takes precedence over global user config.
        write_file(
            &nested_cfg,
            format!(
                "basalt_root = {}\n",
                serde_json::to_string(nested_dir.to_string_lossy().as_ref()).unwrap()
            ),
        );
        let loaded = resolve_config(&cwd, Some(global_cfg.clone())).unwrap();
        assert_eq!(loaded.basalt_root, nested_dir);

        // 4. Local <cwd>/bexe.toml takes precedence over nested and global.
        write_file(
            &local_cfg,
            format!(
                "basalt_root = {}\n",
                serde_json::to_string(local_dir.to_string_lossy().as_ref()).unwrap()
            ),
        );
        let loaded = resolve_config(&cwd, Some(global_cfg.clone())).unwrap();
        assert_eq!(loaded.basalt_root, local_dir);

        // 5. Zero-config fallback when no config files exist and cwd contains bin/basalt.
        fs::remove_file(&local_cfg).unwrap();
        fs::remove_file(&nested_cfg).unwrap();
        let loaded = resolve_config(&cwd, Some(temp.path().join("missing/bexe.toml"))).unwrap();
        assert_eq!(loaded.basalt_root, cwd);
        assert_eq!(loaded.basalt_exe, cwd.join(basalt_exe_rel()));

        // 6. MissingConfig error when neither config files nor bin/basalt exist.
        fs::remove_file(cwd.join(basalt_exe_rel())).unwrap();
        let missing_user = temp.path().join("missing/bexe.toml");
        let err = resolve_config(&cwd, Some(missing_user.clone())).unwrap_err();
        match &err {
            ConfigError::MissingConfig { searched } => {
                assert_eq!(searched, &vec![local_cfg, nested_cfg, missing_user]);
            }
            other => panic!("expected MissingConfig, got {other:?}"),
        }
        assert!(err.to_string().contains("bexe init"));
    }

    #[test]
    fn init_creates_config_respects_force_and_reports_preflight() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("cwd");
        fs::create_dir_all(&cwd).unwrap();

        let basalt_root = temp.path().join("basalt app");
        write_file(&basalt_root.join(basalt_exe_rel()), b"");
        write_file(
            &basalt_root.join("basalt_config.json"),
            r#"{"version":2,"models":[{"model":"m.basalt"}]}"#,
        );
        write_file(&basalt_root.join(".api-key"), "secret-token\n");

        // Target path helper handles --local vs user config path.
        let user_target = temp.path().join("config/bexe/bexe.toml");
        assert_eq!(
            init_target_path(&cwd, false, Some(user_target.clone())),
            user_target
        );
        assert_eq!(
            init_target_path(&cwd, true, Some(user_target.clone())),
            cwd.join("bexe.toml")
        );
        assert_eq!(init_target_path(&cwd, false, None), cwd.join("bexe.toml"));

        // Non-interactive without --basalt-root fails cleanly.
        let mut empty_in = io::Cursor::new(Vec::<u8>::new());
        let mut out = Vec::new();
        let err = init_config_at(
            &cwd,
            &user_target,
            None,
            false,
            false,
            &mut empty_in,
            &mut out,
        )
        .unwrap_err();
        assert!(err.to_string().contains("--basalt-root"));
        assert!(!user_target.exists());

        // Non-interactive with --basalt-root writes valid TOML and prints pre-flight checks.
        let mut out = Vec::new();
        let loaded = init_config_at(
            &cwd,
            &user_target,
            Some(basalt_root.clone()),
            false,
            false,
            &mut empty_in,
            &mut out,
        )
        .unwrap();
        assert_eq!(loaded.basalt_root, basalt_root);
        assert_eq!(loaded.basalt_exe, basalt_root.join(basalt_exe_rel()));
        assert_eq!(loaded.config_dir, basalt_root);
        assert_eq!(loaded.config_pattern, "basalt_config*.json");
        assert_eq!(loaded.api_key_file, basalt_root.join(".api-key"));
        let summary = String::from_utf8(out).unwrap();
        assert!(summary.contains("Created "));
        assert!(summary.contains("basalt_exe: ok"));
        assert!(summary.contains("configs: ok (1 found)"));
        assert!(summary.contains("api_key_file: ok"));

        // Re-running without --force refuses to overwrite.
        let mut out = Vec::new();
        let err = init_config_at(
            &cwd,
            &user_target,
            Some(basalt_root.clone()),
            false,
            false,
            &mut empty_in,
            &mut out,
        )
        .unwrap_err();
        assert!(err.to_string().contains("--force"));

        // Re-running with --force and an empty basalt dir overwrites and warns about missing pieces.
        let empty_root = temp.path().join("empty_basalt");
        fs::create_dir_all(&empty_root).unwrap();
        let mut out = Vec::new();
        let reloaded = init_config_at(
            &cwd,
            &user_target,
            Some(empty_root.clone()),
            true,
            false,
            &mut empty_in,
            &mut out,
        )
        .unwrap();
        assert_eq!(reloaded.basalt_root, empty_root);
        let summary = String::from_utf8(out).unwrap();
        assert!(summary.contains("basalt_exe: warning"));
        assert!(summary.contains("configs: warning"));
        assert!(summary.contains("api_key_file: no key file"));

        // An existing but empty key file is also no key, not a warning.
        let empty_key_root = temp.path().join("empty_key_basalt");
        fs::create_dir_all(&empty_key_root).unwrap();
        write_file(&empty_key_root.join(".api-key"), "  \n");
        let mut out = Vec::new();
        init_config_at(
            &cwd,
            &user_target,
            Some(empty_key_root),
            true,
            false,
            &mut empty_in,
            &mut out,
        )
        .unwrap();
        let summary = String::from_utf8(out).unwrap();
        assert!(summary.contains("api_key_file: empty"));
    }

    #[test]
    fn init_interactive_uses_detected_default_on_empty_line() {
        let temp = tempfile::tempdir().unwrap();
        let basalt_root = temp.path().join("basalt");
        let cwd = basalt_root.join("subdir");
        fs::create_dir_all(&cwd).unwrap();
        write_file(&basalt_root.join(basalt_exe_rel()), b"");

        let target = cwd.join("bexe.toml");
        let mut input = io::Cursor::new(b"\n".to_vec());
        let mut output = Vec::new();
        let loaded =
            init_config_at(&cwd, &target, None, false, true, &mut input, &mut output).unwrap();
        assert_eq!(loaded.basalt_root, basalt_root);
        let prompt = String::from_utf8(output).unwrap();
        assert!(prompt.contains("Path to Basalt root ["));
    }

    #[test]
    fn no_update_check_flag_respects_the_forwarding_boundary() {
        let picker = Cli::try_parse_from(["bexe", "--no-update-check"]).unwrap();
        assert!(picker.no_update_check);
        // After `--`, the flag is forwarded to Basalt and never disables the
        // Bexe update check.
        let direct =
            Cli::try_parse_from(["bexe", "run", "model.json", "--", "--no-update-check"]).unwrap();
        assert!(!direct.no_update_check);
        let Some(Command::Run { forwarded, .. }) = direct.command else {
            panic!("expected run");
        };
        assert_eq!(forwarded, [OsString::from("--no-update-check")]);
        let check = Cli::try_parse_from(["bexe", "check-update", "--json"]).unwrap();
        assert!(matches!(
            check.command,
            Some(Command::CheckUpdate { json: true })
        ));
        let check = Cli::try_parse_from(["bexe", "check-update"]).unwrap();
        assert!(matches!(
            check.command,
            Some(Command::CheckUpdate { json: false })
        ));
    }

    #[test]
    fn parses_crystal_mode_flag_and_default() {
        let default_cli = Cli::try_parse_from(["bexe"]).unwrap();
        assert_eq!(default_cli.crystal_mode, CliCrystalMode::Auto);
        assert_eq!(
            tui::CrystalMode::from(default_cli.crystal_mode),
            tui::CrystalMode::Auto
        );

        for (arg, expected) in [
            ("auto", tui::CrystalMode::Auto),
            ("large", tui::CrystalMode::Large),
            ("compact", tui::CrystalMode::Compact),
            ("glyph", tui::CrystalMode::Glyph),
        ] {
            let cli = Cli::try_parse_from(["bexe", "--crystal-mode", arg]).unwrap();
            assert_eq!(tui::CrystalMode::from(cli.crystal_mode), expected);
        }
    }
}
