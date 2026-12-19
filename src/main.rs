use bexe::config::{BexeConfig, ConfigError, DiscoveredConfig, discover, read_basalt_config};
use bexe::integration::rex::{RexEnv, RexReporter};
use bexe::launcher;
use bexe::platform;
use bexe::tui;
use clap::{Parser, Subcommand};
use std::error::Error;
use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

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
    match cli.command {
        Some(Command::List) => {
            list(cli.config)?;
            Ok(ExitCode::SUCCESS)
        }
        Some(Command::Run {
            basalt_config,
            forwarded,
        }) => run_direct(cli.config, basalt_config, forwarded),
        None => interactive(cli.config),
    }
}

fn interactive(config_path: Option<PathBuf>) -> Result<ExitCode, Box<dyn Error>> {
    let (config, entries) = load(config_path)?;
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        print_entries(&entries);
        return Ok(ExitCode::SUCCESS);
    }
    let mut rex = RexReporter::new(config.rex, RexEnv::from_process());
    tui::run(&config, entries, &mut rex)?;
    Ok(ExitCode::SUCCESS)
}

fn run_direct(
    bexe_config_path: Option<PathBuf>,
    basalt_config: PathBuf,
    forwarded: Vec<OsString>,
) -> Result<ExitCode, Box<dyn Error>> {
    let config = load_config(bexe_config_path)?;
    let resolved = resolve_basalt_config(&config, &basalt_config);
    let preview = read_basalt_config(&resolved)?;
    let mut rex = RexReporter::new(config.rex, RexEnv::from_process());
    let code = if io::stdin().is_terminal() && io::stdout().is_terminal() {
        tui::run_session(&config, &preview, &forwarded, &mut rex)?
    } else {
        let shutdown = platform::Shutdown::new()?;
        launcher::run_plain(&config, &preview, &forwarded, &shutdown, &mut rex)?
    };
    Ok(platform::to_process_exit_code(code))
}

fn list(config_path: Option<PathBuf>) -> Result<(), ConfigError> {
    let (_, entries) = load(config_path)?;
    print_entries(&entries);
    Ok(())
}

fn load_config(config_path: Option<PathBuf>) -> Result<BexeConfig, ConfigError> {
    let raw_path = config_path.unwrap_or_else(default_config_path);
    BexeConfig::load(raw_path)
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
            println!(
                "  host={} port={} models={}",
                available(&preview.host),
                available(&preview.port),
                preview.models.len()
            );
            for model in &preview.models {
                println!(
                    "  - {} | model={} | context={} | kv={} | gpu={}",
                    model.alias.as_deref().unwrap_or(model.model.as_str()),
                    model.model,
                    available(&model.context),
                    available(&model.quantization),
                    available(&model.devices)
                );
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

fn default_config_path() -> PathBuf {
    let local = PathBuf::from("bexe.toml");
    if local.is_file() {
        return local;
    }
    // The repository keeps Bexe in brunner beside the Basalt root. This
    // fallback lets the root-level symlink work without another config file.
    let nested = PathBuf::from("brunner").join("bexe.toml");
    if nested.is_file() { nested } else { local }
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
}
