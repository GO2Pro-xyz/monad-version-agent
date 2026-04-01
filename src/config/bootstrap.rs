use crate::config::DEFAULT_RUNTIME_DIR;
use crate::errors::AppError;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

pub const BOOTSTRAP_SCHEMA_VERSION: u32 = 8;

fn default_rpc_endpoint() -> String {
    "127.0.0.1:8080".to_string()
}

fn default_monad_node_toml_path() -> String {
    "/home/monad/monad-bft/config/node.toml".to_string()
}

fn default_validator_keystore_path() -> String {
    "/home/monad/monad-bft/config/id-secp".to_string()
}

fn default_validator_keystore_binary() -> String {
    "monad-keystore".to_string()
}

fn default_chain_gateway_mode() -> String {
    "mock".to_string()
}

fn default_policy_source() -> String {
    "installer".to_string()
}

fn default_runtime_dir() -> String {
    DEFAULT_RUNTIME_DIR.to_string()
}

fn default_method_is_attested() -> String {
    "hasAttestFirst".to_string()
}

fn default_method_latest_version() -> String {
    "getLatestVersion".to_string()
}

fn default_method_next_nonce() -> String {
    "getNextNonce".to_string()
}

fn default_method_attest_first() -> String {
    "attestFirst".to_string()
}

fn default_method_attest_update() -> String {
    "attestUpdate".to_string()
}

fn default_confirmation_timeout_secs() -> u64 {
    120
}

fn default_attestation_deadline_window_secs() -> u64 {
    300
}

fn default_release_ttl_cap_hours() -> u64 {
    240
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BootstrapState {
    pub schema_version: u32,

    #[serde(default = "default_runtime_dir")]
    pub runtime_dir: String,

    pub rpc_endpoint: String,
    #[serde(default = "default_monad_node_toml_path")]
    pub monad_node_toml_path: String,

    #[serde(default = "default_validator_keystore_path")]
    pub validator_keystore_path: String,
    #[serde(default = "default_validator_keystore_binary")]
    pub validator_keystore_binary: String,

    #[serde(default = "default_chain_gateway_mode")]
    pub chain_gateway_mode: String,
    #[serde(default = "default_policy_source")]
    pub policy_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registry_abi_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_policy_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_queue_path: Option<String>,

    #[serde(default = "default_method_is_attested")]
    pub registry_method_is_attested: String,
    #[serde(default = "default_method_latest_version")]
    pub registry_method_latest_version: String,
    #[serde(default = "default_method_next_nonce")]
    pub registry_method_next_nonce: String,
    #[serde(default = "default_method_attest_first")]
    pub registry_method_attest_first: String,
    #[serde(default = "default_method_attest_update")]
    pub registry_method_attest_update: String,

    #[serde(default = "default_confirmation_timeout_secs")]
    pub confirmation_timeout_secs: u64,
    #[serde(default = "default_attestation_deadline_window_secs")]
    pub attestation_deadline_window_secs: u64,
    #[serde(default = "default_release_ttl_cap_hours")]
    pub release_ttl_cap_hours: u64,

    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mock_chain_state_path: Option<String>,

    #[serde(default)]
    pub chain_id: Option<u64>,
    #[serde(default)]
    pub validator_id: Option<u64>,
    #[serde(default)]
    pub validator_secp_pubkey: Option<String>,
}

impl Default for BootstrapState {
    fn default() -> Self {
        Self {
            schema_version: BOOTSTRAP_SCHEMA_VERSION,
            runtime_dir: default_runtime_dir(),
            rpc_endpoint: default_rpc_endpoint(),
            monad_node_toml_path: default_monad_node_toml_path(),
            validator_keystore_path: default_validator_keystore_path(),
            validator_keystore_binary: default_validator_keystore_binary(),
            chain_gateway_mode: default_chain_gateway_mode(),
            policy_source: default_policy_source(),
            registry_abi_path: None,
            update_policy_path: None,
            release_queue_path: None,
            registry_method_is_attested: default_method_is_attested(),
            registry_method_latest_version: default_method_latest_version(),
            registry_method_next_nonce: default_method_next_nonce(),
            registry_method_attest_first: default_method_attest_first(),
            registry_method_attest_update: default_method_attest_update(),
            confirmation_timeout_secs: default_confirmation_timeout_secs(),
            attestation_deadline_window_secs: default_attestation_deadline_window_secs(),
            release_ttl_cap_hours: default_release_ttl_cap_hours(),
            mock_chain_state_path: None,
            chain_id: None,
            validator_id: None,
            validator_secp_pubkey: None,
        }
    }
}

impl BootstrapState {
    pub fn effective_runtime_dir(&self) -> String {
        let trimmed = self.runtime_dir.trim();
        if trimmed.is_empty() {
            DEFAULT_RUNTIME_DIR.to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn resolved_registry_abi_path(&self) -> String {
        resolve_runtime_child_path(
            &self.effective_runtime_dir(),
            self.registry_abi_path.as_deref(),
            "version-registry.abi.json",
        )
    }

    pub fn resolved_mock_chain_state_path(&self) -> String {
        resolve_runtime_child_path(
            &self.effective_runtime_dir(),
            self.mock_chain_state_path.as_deref(),
            "mock-chain-state.json",
        )
    }

    pub fn resolved_update_policy_path(&self) -> String {
        resolve_runtime_child_path(
            &self.effective_runtime_dir(),
            self.update_policy_path.as_deref(),
            "update-policy.json",
        )
    }

    pub fn resolved_release_queue_path(&self) -> String {
        resolve_runtime_child_path(
            &self.effective_runtime_dir(),
            self.release_queue_path.as_deref(),
            "release-queue.json",
        )
    }

    pub fn resolved_log_dir(&self) -> String {
        Path::new(&self.effective_runtime_dir())
            .join("logs")
            .to_string_lossy()
            .into_owned()
    }
}

fn resolve_runtime_child_path(
    runtime_dir: &str,
    explicit_path: Option<&str>,
    default_name: &str,
) -> String {
    if let Some(explicit_path) = explicit_path.map(str::trim).filter(|path| !path.is_empty()) {
        return explicit_path.to_string();
    }

    Path::new(runtime_dir)
        .join(default_name)
        .to_string_lossy()
        .into_owned()
}

#[derive(Debug, Clone)]
pub struct BootstrapStore {
    path: PathBuf,
}

impl BootstrapStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load_or_default(&self) -> Result<BootstrapState, AppError> {
        if !self.path.exists() {
            return Ok(BootstrapState::default());
        }

        let content = fs::read_to_string(&self.path)?;
        let mut state: BootstrapState = serde_json::from_str(&content)?;
        if state.schema_version != BOOTSTRAP_SCHEMA_VERSION {
            state.schema_version = BOOTSTRAP_SCHEMA_VERSION;
        }
        Ok(state)
    }

    pub fn save_atomic(&self, state: &BootstrapState) -> Result<(), AppError> {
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
    use super::{BootstrapState, BootstrapStore};

    #[test]
    fn save_and_load_round_trip() {
        let temp_dir = std::env::temp_dir().join(format!(
            "validator-version-agent-bootstrap-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&temp_dir);
        let state_path = temp_dir.join("bootstrap.json");
        let store = BootstrapStore::new(state_path);

        let state = BootstrapState {
            chain_id: Some(10143),
            validator_id: Some(73),
            validator_secp_pubkey: Some(
                "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242".to_string(),
            ),
            ..BootstrapState::default()
        };
        store.save_atomic(&state).expect("write should succeed");

        let loaded = store.load_or_default().expect("read should succeed");
        assert_eq!(loaded.chain_id, Some(10143));
        assert_eq!(loaded.validator_id, Some(73));
        assert_eq!(loaded.rpc_endpoint, "127.0.0.1:8080");
    }

    #[test]
    fn runtime_dir_derives_default_paths() {
        let state = BootstrapState {
            runtime_dir: "/tmp/validator-version-agent".to_string(),
            ..BootstrapState::default()
        };

        assert_eq!(
            state.resolved_registry_abi_path(),
            "/tmp/validator-version-agent/version-registry.abi.json"
        );
        assert_eq!(
            state.resolved_mock_chain_state_path(),
            "/tmp/validator-version-agent/mock-chain-state.json"
        );
        assert_eq!(
            state.resolved_update_policy_path(),
            "/tmp/validator-version-agent/update-policy.json"
        );
        assert_eq!(
            state.resolved_release_queue_path(),
            "/tmp/validator-version-agent/release-queue.json"
        );
        assert_eq!(
            state.resolved_log_dir(),
            "/tmp/validator-version-agent/logs"
        );
    }
}
