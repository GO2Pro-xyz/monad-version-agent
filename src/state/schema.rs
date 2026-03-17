use serde::{Deserialize, Serialize};

pub const STATE_SCHEMA_VERSION: u32 = 4;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AgentState {
    pub schema_version: u32,
    #[serde(default)]
    pub last_observed_monad_rpc_tag: Option<String>,
    #[serde(default)]
    pub last_observed_monad_rpc_commit: Option<String>,
    #[serde(default)]
    pub last_onchain_monad_rpc_tag: Option<String>,
    #[serde(default)]
    pub last_onchain_monad_rpc_commit: Option<String>,
    #[serde(default)]
    pub last_attest_tx_hash: Option<String>,
    #[serde(default)]
    pub last_update_tx_hash: Option<String>,
    #[serde(default)]
    pub last_successful_sync_unix: Option<u64>,
    #[serde(default)]
    pub pending_monad_rpc_tag: Option<String>,
    #[serde(default)]
    pub pending_monad_rpc_commit: Option<String>,
    #[serde(default)]
    pub pending_attested_at_unix: Option<u64>,
}

impl Default for AgentState {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            last_observed_monad_rpc_tag: None,
            last_observed_monad_rpc_commit: None,
            last_onchain_monad_rpc_tag: None,
            last_onchain_monad_rpc_commit: None,
            last_attest_tx_hash: None,
            last_update_tx_hash: None,
            last_successful_sync_unix: None,
            pending_monad_rpc_tag: None,
            pending_monad_rpc_commit: None,
            pending_attested_at_unix: None,
        }
    }
}
