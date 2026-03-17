use crate::errors::AppError;
use std::io::Read;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::warn;

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub initial_backoff: Duration,
    pub max_backoff: Duration,
    pub jitter_percent: u8,
}

impl RetryPolicy {
    pub fn standard_external() -> Self {
        Self {
            max_retries: 3,
            initial_backoff: Duration::from_millis(300),
            max_backoff: Duration::from_millis(2500),
            jitter_percent: 20,
        }
    }

    fn backoff_for_retry_index(&self, retry_index: u32) -> Duration {
        let shift = retry_index.min(10);
        let multiplier = 1u64 << shift;
        let base_ms = self
            .initial_backoff
            .as_millis()
            .saturating_mul(u128::from(multiplier))
            .min(self.max_backoff.as_millis()) as u64;

        let max_jitter_ms = base_ms
            .saturating_mul(u64::from(self.jitter_percent))
            .saturating_div(100);
        let jitter_ms = if max_jitter_ms == 0 {
            0
        } else {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.subsec_nanos() as u64)
                .unwrap_or(0);
            nanos % (max_jitter_ms + 1)
        };

        Duration::from_millis(base_ms.saturating_add(jitter_ms))
    }
}

pub fn retry_blocking<T, F, P>(
    operation: &str,
    policy: RetryPolicy,
    should_retry: P,
    mut operation_fn: F,
) -> Result<T, AppError>
where
    F: FnMut() -> Result<T, AppError>,
    P: Fn(&AppError) -> bool,
{
    let mut attempt = 0u32;
    loop {
        match operation_fn() {
            Ok(value) => return Ok(value),
            Err(error) if should_retry(&error) && attempt < policy.max_retries => {
                let backoff = policy.backoff_for_retry_index(attempt);
                warn!(
                    "operation `{}` failed (attempt {}/{}), retrying in {:?}: {}",
                    operation,
                    attempt + 1,
                    policy.max_retries + 1,
                    backoff,
                    error
                );
                thread::sleep(backoff);
                attempt += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

pub fn run_command_with_timeout(
    command: &mut Command,
    operation: &str,
    timeout: Duration,
) -> Result<Output, AppError> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| AppError::ProcessFailure {
        command: operation.to_string(),
        reason: error.to_string(),
    })?;

    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().map_err(|error| AppError::ProcessFailure {
            command: operation.to_string(),
            reason: error.to_string(),
        })? {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            if let Some(mut pipe) = child.stdout.take() {
                pipe.read_to_end(&mut stdout)?;
            }
            if let Some(mut pipe) = child.stderr.take() {
                pipe.read_to_end(&mut stderr)?;
            }
            return Ok(Output {
                status,
                stdout,
                stderr,
            });
        }

        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AppError::ExternalTimeout {
                operation: operation.to_string(),
                timeout_secs: timeout.as_secs(),
            });
        }

        thread::sleep(Duration::from_millis(25));
    }
}
