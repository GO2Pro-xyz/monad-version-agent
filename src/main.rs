use serde_json::json;
use std::env;
use tracing::info;
use validator_version_agent::app::lifecycle;
use validator_version_agent::config::env::preload_default_env_files;
use validator_version_agent::errors::AppError;
use validator_version_agent::telemetry;

const HELP_TEXT: &str = "\
validator-version-agent

One-shot validator version reconciliation agent for Monad.

USAGE:
  validator-version-agent [OPTIONS]

OPTIONS:
  -h, --help       Print help
  -V, --version    Print version (JSON)

REQUIRED ENV:
  TX_SENDER_PRIVATE_KEY (or GAS_PAYER_PRIVATE_KEY)
  REGISTRY_CONTRACT_ADDRESS (or VERSION_REGISTRY_CONTRACT_ADDRESS)
  KEYSTORE_PASSWORD (or /home/monad/.env)

OPTIONAL ENV:
  AGENT_BOOTSTRAP_STATE_PATH (default: /home/monad/.monad-version-agent/bootstrap-state.json)
  AGENT_RUN_ONCE=true (compatibility flag; the binary already runs one pass and exits)
  AGENT_SAVE_LOGS=true (write per-run logs to <runtime_dir>/logs/<unix_timestamp>.log)
";

enum CliAction {
    Run,
    PrintHelp,
    PrintVersion,
}

fn main() {
    match parse_cli_args(env::args().skip(1)) {
        Ok(CliAction::PrintHelp) => {
            println!("{HELP_TEXT}");
            return;
        }
        Ok(CliAction::PrintVersion) => {
            println!("{}", version_json());
            return;
        }
        Ok(CliAction::Run) => {}
        Err(message) => {
            eprintln!("{message}");
            eprintln!("Run `validator-version-agent --help` for usage.");
            std::process::exit(2);
        }
    }

    if let Err(error) = try_main() {
        eprintln!("WARN run outcome=warning-exit error=\"{error}\"");
    }
}

fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: Iterator<Item = String>,
{
    let args: Vec<String> = args.collect();
    if args.is_empty() {
        return Ok(CliAction::Run);
    }
    if args.len() > 1 {
        return Err(format!("unexpected arguments: {}", args.join(" ")));
    }

    match args[0].as_str() {
        "-h" | "--help" => Ok(CliAction::PrintHelp),
        "-V" | "--version" => Ok(CliAction::PrintVersion),
        other => Err(format!("unexpected argument `{other}`")),
    }
}

fn version_json() -> String {
    json!({
        "name": env!("CARGO_PKG_NAME"),
        "version": env!("CARGO_PKG_VERSION"),
        "tag": option_env!("AGENT_BUILD_TAG"),
        "commit": option_env!("AGENT_BUILD_COMMIT"),
    })
    .to_string()
}

fn try_main() -> Result<(), AppError> {
    preload_default_env_files();
    let log_path = telemetry::init()?;
    if let Some(log_path) = log_path {
        info!("persistent log file enabled: {}", log_path.display());
    }
    lifecycle::run()
}
