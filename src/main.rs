use bexe::config::{BexeConfig, ConfigError, DiscoveredConfig, discover};
use bexe::{launcher, tui};
use clap::{Parser, Subcommand};
use std::error::Error;
use std::io::{self, IsTerminal};
use std::path::PathBuf;
use std::process::{ExitCode, ExitStatus};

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
        None => interactive(cli.config),
    }
}

fn interactive(config_path: Option<PathBuf>) -> Result<ExitCode, Box<dyn Error>> {
    let (config, entries) = load(config_path)?;
    if io::stdin().is_terminal() && io::stdout().is_terminal() {
        if let Some(preview) = tui::run(entries)? {
            // tui::run has restored the terminal before returning a selection.
            let status = launcher::launch(&config, &preview, &[])?;
            return Ok(exit_code(status));
        }
        return Ok(ExitCode::SUCCESS);
    }
    print_entries(&entries);
    Ok(ExitCode::SUCCESS)
}

fn list(config_path: Option<PathBuf>) -> Result<(), ConfigError> {
    let (_, entries) = load(config_path)?;
    print_entries(&entries);
    Ok(())
}

fn load(config_path: Option<PathBuf>) -> Result<(BexeConfig, Vec<DiscoveredConfig>), ConfigError> {
    let config_path = config_path.unwrap_or_else(default_config_path);
    let config = BexeConfig::load(config_path)?;
    let entries = discover(&config)?;
    Ok((config, entries))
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

fn exit_code(status: ExitStatus) -> ExitCode {
    match status.code() {
        Some(code) => ExitCode::from(code.clamp(0, 255) as u8),
        None => ExitCode::FAILURE,
    }
}

fn available(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("unavailable")
}
