use crate::config::bootstrap::BootstrapStore;
use crate::config::env::bootstrap_state_path_from_env;
use crate::errors::AppError;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

pub fn init() -> Result<Option<PathBuf>, AppError> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let stderr_layer = fmt::layer().with_target(false);

    if !save_logs_enabled()? {
        tracing_subscriber::registry()
            .with(filter)
            .with(stderr_layer)
            .try_init()
            .map_err(|error| AppError::Telemetry(error.to_string()))?;
        return Ok(None);
    }

    let (log_path, log_file) = create_log_file()?;
    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_target(false)
        .with_writer(Mutex::new(log_file));

    tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .with(file_layer)
        .try_init()
        .map_err(|error| AppError::Telemetry(error.to_string()))?;

    Ok(Some(log_path))
}

fn save_logs_enabled() -> Result<bool, AppError> {
    parse_bool_env("AGENT_SAVE_LOGS", false)
}

fn parse_bool_env(key: &str, default: bool) -> Result<bool, AppError> {
    let Ok(value) = std::env::var(key) else {
        return Ok(default);
    };

    let trimmed = value.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Ok(default);
    }

    match trimmed.as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        _ => Err(AppError::Telemetry(format!(
            "invalid `{key}` value `{trimmed}`: expected true/false"
        ))),
    }
}

fn create_log_file() -> Result<(PathBuf, File), AppError> {
    let bootstrap_state_path = bootstrap_state_path_from_env();
    let bootstrap_store = BootstrapStore::new(bootstrap_state_path);
    let bootstrap_state = bootstrap_store.load_or_default()?;
    let log_dir = PathBuf::from(bootstrap_state.resolved_log_dir());
    fs::create_dir_all(&log_dir)?;

    let unix_timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::Telemetry(error.to_string()))?
        .as_secs();

    for suffix in 0..1024 {
        let filename = if suffix == 0 {
            format!("{unix_timestamp}.log")
        } else {
            format!("{unix_timestamp}-{suffix}.log")
        };
        let log_path = log_dir.join(filename);
        match OpenOptions::new()
            .create_new(true)
            .append(true)
            .open(&log_path)
        {
            Ok(file) => return Ok((log_path, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(AppError::Io(error)),
        }
    }

    Err(AppError::Telemetry(format!(
        "failed to allocate a unique log file in {}",
        log_dir.display()
    )))
}
