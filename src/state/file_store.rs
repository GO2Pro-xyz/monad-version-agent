use crate::errors::AppError;
use crate::state::schema::{AgentState, STATE_SCHEMA_VERSION};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load_or_default(&self) -> Result<AgentState, AppError> {
        if !self.path.exists() {
            return Ok(AgentState::default());
        }

        let content = fs::read_to_string(&self.path)?;
        let mut state: AgentState = serde_json::from_str(&content)?;
        if state.schema_version != STATE_SCHEMA_VERSION {
            state.schema_version = STATE_SCHEMA_VERSION;
        }
        Ok(state)
    }

    pub fn save_atomic(&self, state: &AgentState) -> Result<(), AppError> {
        if let Some(parent_dir) = self.path.parent() {
            fs::create_dir_all(parent_dir)?;
        }

        let tmp_path = self.path.with_extension("json.tmp");
        let file = File::create(&tmp_path)?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, state)?;
        writer.flush()?;
        drop(writer);

        fs::rename(tmp_path, &self.path)?;
        Ok(())
    }
}

trait FlushExt {
    fn flush(&mut self) -> Result<(), AppError>;
}

impl FlushExt for BufWriter<File> {
    fn flush(&mut self) -> Result<(), AppError> {
        use std::io::Write;
        Write::flush(self).map_err(AppError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::StateStore;
    use crate::state::schema::AgentState;

    #[test]
    fn save_and_load_round_trip() {
        let temp_dir = std::env::temp_dir().join(format!(
            "validator-version-agent-state-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&temp_dir);
        let state_path = temp_dir.join("state.json");
        let store = StateStore::new(state_path);

        let state = AgentState {
            last_observed_monad_rpc_tag: Some("v0.13.0".to_string()),
            last_observed_monad_rpc_commit: Some(
                "0a9cbb8227207a7b33ddf5caf7bd796e855df99f".to_string(),
            ),
            pending_monad_rpc_tag: Some("v0.13.1".to_string()),
            pending_monad_rpc_commit: Some("1a9cbb8227207a7b33ddf5caf7bd796e855df990".to_string()),
            pending_attested_at_unix: Some(1_736_000_000),
            ..AgentState::default()
        };
        store.save_atomic(&state).expect("write should succeed");

        let loaded = store.load_or_default().expect("read should succeed");
        assert_eq!(
            loaded.last_observed_monad_rpc_tag.as_deref(),
            Some("v0.13.0")
        );
        assert_eq!(loaded.pending_monad_rpc_tag.as_deref(), Some("v0.13.1"));
        assert_eq!(loaded.pending_attested_at_unix, Some(1_736_000_000));
    }
}
