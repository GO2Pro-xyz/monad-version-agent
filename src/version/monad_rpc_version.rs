use crate::errors::AppError;
use crate::resilience::{RetryPolicy, retry_blocking, run_command_with_timeout};
use serde::Deserialize;
use std::process::Command;
use std::time::Duration;

const MONAD_RPC_VERSION_TIMEOUT_SECS: u64 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonadRpcVersion {
    pub monad_rpc_tag: String,
    pub monad_rpc_commit: String,
    pub raw_output_line: String,
}

pub struct MonadRpcVersionReader {
    monad_rpc_binary: String,
}

impl MonadRpcVersionReader {
    pub fn new(monad_rpc_binary: String) -> Self {
        Self { monad_rpc_binary }
    }

    pub fn read(&self) -> Result<MonadRpcVersion, AppError> {
        let stdout = retry_blocking(
            "monad-rpc --version",
            RetryPolicy::standard_external(),
            |error| matches!(error, AppError::ExternalTimeout { .. }),
            || {
                let mut command = Command::new(&self.monad_rpc_binary);
                command.arg("--version");

                let output = run_command_with_timeout(
                    &mut command,
                    "monad-rpc --version",
                    Duration::from_secs(MONAD_RPC_VERSION_TIMEOUT_SECS),
                )?;

                if !output.status.success() {
                    return Err(AppError::ProcessFailure {
                        command: format!("{} --version", self.monad_rpc_binary),
                        reason: String::from_utf8_lossy(&output.stderr).trim().to_string(),
                    });
                }

                Ok(String::from_utf8_lossy(&output.stdout).into_owned())
            },
        )?;

        parse_monad_rpc_version_output(&stdout)
    }
}

#[derive(Debug, Deserialize)]
struct MonadRpcVersionPayload {
    commit: String,
    tag: String,
}

pub fn parse_monad_rpc_version_output(stdout: &str) -> Result<MonadRpcVersion, AppError> {
    let line = stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| AppError::InvalidCommandOutput {
            command: "monad-rpc --version".to_string(),
            reason: "stdout is empty".to_string(),
        })?;

    let json_start = line
        .find('{')
        .ok_or_else(|| AppError::InvalidCommandOutput {
            command: "monad-rpc --version".to_string(),
            reason: "missing JSON payload".to_string(),
        })?;
    let json_payload = &line[json_start..];

    let payload: MonadRpcVersionPayload =
        serde_json::from_str(json_payload).map_err(|error| AppError::InvalidCommandOutput {
            command: "monad-rpc --version".to_string(),
            reason: format!("invalid JSON payload: {error}"),
        })?;

    let tag = payload.tag.trim();
    if tag.is_empty() {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-rpc --version".to_string(),
            reason: "tag is empty".to_string(),
        });
    }

    let commit = payload.commit.trim().to_ascii_lowercase();
    if commit.is_empty() {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-rpc --version".to_string(),
            reason: "commit is empty".to_string(),
        });
    }
    if !commit
        .chars()
        .all(|character| character.is_ascii_hexdigit())
    {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-rpc --version".to_string(),
            reason: "commit must be hex".to_string(),
        });
    }

    Ok(MonadRpcVersion {
        monad_rpc_tag: tag.to_string(),
        monad_rpc_commit: commit,
        raw_output_line: line.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::parse_monad_rpc_version_output;

    #[test]
    fn parse_version_output_maps_tag_and_commit() {
        let output = r#"monad-rpc {"commit":"0a9cbb8227207a7b33ddf5caf7bd796e855df99f","tag":"v0.13.0","branch":"","modified":true}"#;

        let parsed = parse_monad_rpc_version_output(output).expect("expected valid parse");
        assert_eq!(parsed.monad_rpc_tag, "v0.13.0");
        assert_eq!(
            parsed.monad_rpc_commit,
            "0a9cbb8227207a7b33ddf5caf7bd796e855df99f"
        );
    }

    #[test]
    fn parse_version_output_rejects_missing_json() {
        let output = "monad-rpc version v0.13.0";
        let error = parse_monad_rpc_version_output(output).expect_err("expected parse failure");
        assert!(
            format!("{error}").contains("missing JSON payload"),
            "unexpected error: {error}"
        );
    }
}
