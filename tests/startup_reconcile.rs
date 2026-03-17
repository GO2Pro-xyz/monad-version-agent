use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use validator_version_agent::app::lifecycle::{
    IdentityProvider, PayloadSigner, VersionProvider, startup_reconcile_once,
};
use validator_version_agent::chain::contract_client::{
    ChainGateway, ChainTxReceipt, IdentityTuple,
};
use validator_version_agent::chain::signer::SignatureBundle;
use validator_version_agent::chain::tx_builder::{SignedVersionPayload, VersionPayload};
use validator_version_agent::errors::AppError;
use validator_version_agent::state::file_store::StateStore;
use validator_version_agent::state::schema::AgentState;
use validator_version_agent::version::monad_rpc_version::MonadRpcVersion;

const CONTRACT_ADDRESS: &str = "0x1111111111111111111111111111111111111111";
const DEADLINE_WINDOW_SECS: u64 = 300;

#[test]
fn startup_reconcile_submits_attest_first_when_tuple_is_missing() {
    let version = version("v0.13.0", "0a9cbb8227207a7b33ddf5caf7bd796e855df99f");
    let version_provider = StaticVersionProvider { version };
    let identity_provider = StaticIdentityProvider {
        identity: default_identity(),
    };
    let payload_signer = StaticPayloadSigner;
    let chain_gateway = InMemoryChainGateway::default();

    let state_path = unique_state_path("startup-attest-first");
    let state_store = StateStore::new(state_path);
    let mut state = AgentState::default();

    startup_reconcile_once(
        &mut state,
        &state_store,
        &version_provider,
        &identity_provider,
        &payload_signer,
        &chain_gateway,
        CONTRACT_ADDRESS,
        10143,
        DEADLINE_WINDOW_SECS,
    )
    .expect("startup reconciliation should succeed");

    let counters = chain_gateway.counters();
    assert_eq!(counters.attest_calls, 1);
    assert_eq!(counters.update_calls, 0);
    assert!(state.last_attest_tx_hash.is_some());
    assert!(state.last_update_tx_hash.is_none());
    assert_eq!(state.last_onchain_monad_rpc_tag.as_deref(), Some("v0.13.0"));
    assert_eq!(
        state.last_onchain_monad_rpc_commit.as_deref(),
        Some("0a9cbb8227207a7b33ddf5caf7bd796e855df99f")
    );
}

#[test]
fn startup_reconcile_skips_update_when_versions_match() {
    let identity = default_identity();
    let version = version("v0.13.0", "0a9cbb8227207a7b33ddf5caf7bd796e855df99f");
    let version_provider = StaticVersionProvider {
        version: version.clone(),
    };
    let identity_provider = StaticIdentityProvider {
        identity: identity.clone(),
    };
    let payload_signer = StaticPayloadSigner;
    let chain_gateway = InMemoryChainGateway::default();
    chain_gateway.seed_record(
        &identity,
        payload(1, &version.monad_rpc_tag, &version.monad_rpc_commit),
    );

    let state_path = unique_state_path("startup-same-version");
    let state_store = StateStore::new(state_path);
    let mut state = AgentState::default();

    startup_reconcile_once(
        &mut state,
        &state_store,
        &version_provider,
        &identity_provider,
        &payload_signer,
        &chain_gateway,
        CONTRACT_ADDRESS,
        10143,
        DEADLINE_WINDOW_SECS,
    )
    .expect("startup reconciliation should succeed");

    let counters = chain_gateway.counters();
    assert_eq!(counters.attest_calls, 0);
    assert_eq!(counters.update_calls, 0);
    assert!(state.last_attest_tx_hash.is_none());
    assert!(state.last_update_tx_hash.is_none());
    assert_eq!(state.last_onchain_monad_rpc_tag.as_deref(), Some("v0.13.0"));
}

#[test]
fn startup_reconcile_submits_update_when_versions_differ() {
    let identity = default_identity();
    let current_version = version("v0.13.1", "1a9cbb8227207a7b33ddf5caf7bd796e855df99f");
    let version_provider = StaticVersionProvider {
        version: current_version.clone(),
    };
    let identity_provider = StaticIdentityProvider {
        identity: identity.clone(),
    };
    let payload_signer = StaticPayloadSigner;
    let chain_gateway = InMemoryChainGateway::default();
    chain_gateway.seed_record(
        &identity,
        payload(1, "v0.13.0", "0a9cbb8227207a7b33ddf5caf7bd796e855df99f"),
    );

    let state_path = unique_state_path("startup-update-version");
    let state_store = StateStore::new(state_path);
    let mut state = AgentState::default();

    startup_reconcile_once(
        &mut state,
        &state_store,
        &version_provider,
        &identity_provider,
        &payload_signer,
        &chain_gateway,
        CONTRACT_ADDRESS,
        10143,
        DEADLINE_WINDOW_SECS,
    )
    .expect("startup reconciliation should succeed");

    let counters = chain_gateway.counters();
    assert_eq!(counters.attest_calls, 0);
    assert_eq!(counters.update_calls, 1);
    assert!(state.last_attest_tx_hash.is_none());
    assert!(state.last_update_tx_hash.is_some());
    assert_eq!(state.last_onchain_monad_rpc_tag.as_deref(), Some("v0.13.1"));
}

#[test]
fn startup_reconcile_blocks_send_when_identity_mapping_is_missing() {
    let version = version("v0.13.0", "0a9cbb8227207a7b33ddf5caf7bd796e855df99f");
    let version_provider = StaticVersionProvider { version };
    let identity_provider = FailingIdentityProvider;
    let payload_signer = StaticPayloadSigner;
    let chain_gateway = InMemoryChainGateway::default();

    let state_path = unique_state_path("startup-missing-mapping");
    let state_store = StateStore::new(state_path);
    let mut state = AgentState::default();

    let error = startup_reconcile_once(
        &mut state,
        &state_store,
        &version_provider,
        &identity_provider,
        &payload_signer,
        &chain_gateway,
        CONTRACT_ADDRESS,
        10143,
        DEADLINE_WINDOW_SECS,
    )
    .expect_err("startup reconciliation should fail");

    assert!(
        format!("{error}").contains("validator mapping not found"),
        "unexpected error: {error}"
    );
    let counters = chain_gateway.counters();
    assert_eq!(counters.attest_calls, 0);
    assert_eq!(counters.update_calls, 0);
    assert_eq!(state, AgentState::default());
}

#[test]
fn startup_reconcile_retries_initial_attestation_with_same_attested_at_and_new_deadline() {
    let version = version("v0.13.0", "0a9cbb8227207a7b33ddf5caf7bd796e855df99f");
    let version_provider = StaticVersionProvider { version };
    let identity_provider = StaticIdentityProvider {
        identity: default_identity(),
    };
    let payload_signer = StaticPayloadSigner;
    let chain_gateway = InMemoryChainGateway::default();
    chain_gateway.fail_next_attest_submissions(1);

    let state_path = unique_state_path("startup-attest-retry");
    let state_store = StateStore::new(state_path);
    let mut state = AgentState::default();

    startup_reconcile_once(
        &mut state,
        &state_store,
        &version_provider,
        &identity_provider,
        &payload_signer,
        &chain_gateway,
        CONTRACT_ADDRESS,
        10143,
        DEADLINE_WINDOW_SECS,
    )
    .expect("startup reconciliation should succeed after safe retry");

    let attempts = chain_gateway.attest_attempts();
    assert_eq!(attempts.len(), 2);
    assert_eq!(
        attempts[0].payload.attested_at_unix,
        attempts[1].payload.attested_at_unix
    );
    assert!(attempts[1].deadline_unix > attempts[0].deadline_unix);
    assert_eq!(chain_gateway.counters().attest_calls, 1);
    assert!(state.pending_attested_at_unix.is_none());
}

#[test]
fn startup_reconcile_retries_update_with_same_attested_at_and_new_deadline() {
    let identity = default_identity();
    let current_version = version("v0.13.1", "1a9cbb8227207a7b33ddf5caf7bd796e855df99f");
    let version_provider = StaticVersionProvider {
        version: current_version.clone(),
    };
    let identity_provider = StaticIdentityProvider {
        identity: identity.clone(),
    };
    let payload_signer = StaticPayloadSigner;
    let chain_gateway = InMemoryChainGateway::default();
    chain_gateway.seed_record(
        &identity,
        payload(1, "v0.13.0", "0a9cbb8227207a7b33ddf5caf7bd796e855df99f"),
    );
    chain_gateway.fail_next_update_submissions(1);

    let state_path = unique_state_path("startup-update-retry");
    let state_store = StateStore::new(state_path);
    let mut state = AgentState::default();

    startup_reconcile_once(
        &mut state,
        &state_store,
        &version_provider,
        &identity_provider,
        &payload_signer,
        &chain_gateway,
        CONTRACT_ADDRESS,
        10143,
        DEADLINE_WINDOW_SECS,
    )
    .expect("startup reconciliation should succeed after safe retry");

    let attempts = chain_gateway.update_attempts();
    assert_eq!(attempts.len(), 2);
    assert_eq!(
        attempts[0].payload.attested_at_unix,
        attempts[1].payload.attested_at_unix
    );
    assert!(attempts[1].deadline_unix > attempts[0].deadline_unix);
    assert_eq!(chain_gateway.counters().update_calls, 1);
    assert!(state.pending_attested_at_unix.is_none());
}

#[test]
fn startup_reconcile_keeps_pending_attested_at_when_older_than_new_onchain_timestamp() {
    let identity = default_identity();
    let current_version = version("v0.13.1", "1a9cbb8227207a7b33ddf5caf7bd796e855df99f");
    let version_provider = StaticVersionProvider {
        version: current_version,
    };
    let identity_provider = StaticIdentityProvider {
        identity: identity.clone(),
    };
    let payload_signer = StaticPayloadSigner;
    let chain_gateway = InMemoryChainGateway::default();
    chain_gateway.seed_record(
        &identity,
        payload(50, "v0.13.0", "0a9cbb8227207a7b33ddf5caf7bd796e855df99f"),
    );

    let state_path = unique_state_path("startup-pending-too-old");
    let state_store = StateStore::new(state_path);
    let mut state = AgentState {
        pending_monad_rpc_tag: Some("v0.13.1".to_string()),
        pending_monad_rpc_commit: Some("1a9cbb8227207a7b33ddf5caf7bd796e855df99f".to_string()),
        pending_attested_at_unix: Some(49),
        ..AgentState::default()
    };

    let error = startup_reconcile_once(
        &mut state,
        &state_store,
        &version_provider,
        &identity_provider,
        &payload_signer,
        &chain_gateway,
        CONTRACT_ADDRESS,
        10143,
        DEADLINE_WINDOW_SECS,
    )
    .expect_err("startup reconciliation should reject stale pending attested_at_unix");

    match error {
        AppError::NonIncreasingAttestationTimestamp {
            attested_at_unix,
            previous_onchain_timestamp,
        } => {
            assert_eq!(attested_at_unix, 49);
            assert_eq!(previous_onchain_timestamp, 50);
        }
        other => panic!("unexpected error: {other}"),
    }
    assert_eq!(state.pending_attested_at_unix, Some(49));
}

#[derive(Debug, Clone)]
struct StaticVersionProvider {
    version: MonadRpcVersion,
}

impl VersionProvider for StaticVersionProvider {
    fn read_version(&self) -> Result<MonadRpcVersion, AppError> {
        Ok(self.version.clone())
    }
}

#[derive(Debug, Clone)]
struct StaticIdentityProvider {
    identity: IdentityTuple,
}

impl IdentityProvider for StaticIdentityProvider {
    fn resolve_identity(&self) -> Result<IdentityTuple, AppError> {
        Ok(self.identity.clone())
    }
}

#[derive(Debug, Clone)]
struct StaticPayloadSigner;

impl PayloadSigner for StaticPayloadSigner {
    fn sign_digest_for_identity(
        &self,
        _identity: &IdentityTuple,
        digest_hex: &str,
    ) -> Result<SignatureBundle, AppError> {
        Ok(SignatureBundle {
            digest_hex: digest_hex.to_string(),
            signature_hex:
                "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaabbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb1b"
                    .to_string(),
            r_hex: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            s_hex: "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string(),
            v: 27,
            recovery_id: 0,
        })
    }
}

#[derive(Debug, Clone)]
struct FailingIdentityProvider;

impl IdentityProvider for FailingIdentityProvider {
    fn resolve_identity(&self) -> Result<IdentityTuple, AppError> {
        Err(AppError::ValidatorMappingNotFound {
            secp_pubkey: "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242"
                .to_string(),
        })
    }
}

#[derive(Debug)]
struct InMemoryChainGateway {
    state: Mutex<GatewayState>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct GatewayCounters {
    attest_calls: u32,
    update_calls: u32,
}

#[derive(Debug, Default)]
struct GatewayState {
    sequence: u64,
    counters: GatewayCounters,
    records: BTreeMap<String, VersionPayload>,
    next_nonces: BTreeMap<String, u64>,
    fail_next_attest_submissions: u32,
    fail_next_update_submissions: u32,
    attest_attempts: Vec<SignedVersionPayload>,
    update_attempts: Vec<SignedVersionPayload>,
}

impl Default for InMemoryChainGateway {
    fn default() -> Self {
        Self {
            state: Mutex::new(GatewayState::default()),
        }
    }
}

impl InMemoryChainGateway {
    fn tuple_key(identity: &IdentityTuple) -> String {
        format!(
            "{}:{}",
            identity.validator_id,
            identity.validator_secp_pubkey.to_ascii_lowercase()
        )
    }

    fn seed_record(&self, identity: &IdentityTuple, payload: VersionPayload) {
        let mut guard = self.state.lock().expect("mutex poisoned");
        let key = Self::tuple_key(identity);
        guard.records.insert(key.clone(), payload);
        guard.next_nonces.insert(key, 1);
    }

    fn counters(&self) -> GatewayCounters {
        let guard = self.state.lock().expect("mutex poisoned");
        guard.counters
    }

    fn fail_next_attest_submissions(&self, count: u32) {
        let mut guard = self.state.lock().expect("mutex poisoned");
        guard.fail_next_attest_submissions = count;
    }

    fn fail_next_update_submissions(&self, count: u32) {
        let mut guard = self.state.lock().expect("mutex poisoned");
        guard.fail_next_update_submissions = count;
    }

    fn attest_attempts(&self) -> Vec<SignedVersionPayload> {
        let guard = self.state.lock().expect("mutex poisoned");
        guard.attest_attempts.clone()
    }

    fn update_attempts(&self) -> Vec<SignedVersionPayload> {
        let guard = self.state.lock().expect("mutex poisoned");
        guard.update_attempts.clone()
    }

    fn next_tx_hash(sequence: u64) -> String {
        format!("0x{:064x}", sequence)
    }

    fn now_unix() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time should be monotonic after unix epoch")
            .as_secs()
    }
}

impl ChainGateway for InMemoryChainGateway {
    fn get_next_nonce(&self, identity: &IdentityTuple) -> Result<u64, AppError> {
        let guard = self.state.lock().expect("mutex poisoned");
        let key = Self::tuple_key(identity);
        Ok(guard.next_nonces.get(&key).copied().unwrap_or(0))
    }

    fn is_attest_first_done(&self, identity: &IdentityTuple) -> Result<bool, AppError> {
        let guard = self.state.lock().expect("mutex poisoned");
        Ok(guard.records.contains_key(&Self::tuple_key(identity)))
    }

    fn get_latest_version(
        &self,
        identity: &IdentityTuple,
    ) -> Result<Option<VersionPayload>, AppError> {
        let guard = self.state.lock().expect("mutex poisoned");
        Ok(guard.records.get(&Self::tuple_key(identity)).cloned())
    }

    fn submit_attest_first(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError> {
        let mut guard = self.state.lock().expect("mutex poisoned");
        guard.attest_attempts.push(payload.clone());
        let key = Self::tuple_key(identity);
        if guard.records.contains_key(&key) {
            return Err(AppError::ChainGateway(
                "attestFirst already exists for tuple".to_string(),
            ));
        }

        let expected_nonce = guard.next_nonces.get(&key).copied().unwrap_or(0);
        if payload.nonce != expected_nonce {
            return Err(AppError::ChainGateway(format!(
                "invalid nonce for attestFirst: got {}, expected {}",
                payload.nonce, expected_nonce
            )));
        }
        if payload.deadline_unix <= payload.payload.attested_at_unix {
            return Err(AppError::ChainGateway(
                "attestFirst deadline must be after attested_at_unix".to_string(),
            ));
        }
        if guard.fail_next_attest_submissions > 0 {
            guard.fail_next_attest_submissions -= 1;
            return Err(AppError::ChainGateway(
                "simulated attestFirst confirmation timeout".to_string(),
            ));
        }

        guard.counters.attest_calls += 1;
        guard.sequence += 1;
        let sequence = guard.sequence;
        guard.records.insert(key.clone(), payload.payload.clone());
        guard.next_nonces.insert(key, expected_nonce + 1);
        Ok(ChainTxReceipt {
            tx_hash: Self::next_tx_hash(sequence),
            confirmed_at_unix: Self::now_unix(),
        })
    }

    fn submit_version_update(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError> {
        let mut guard = self.state.lock().expect("mutex poisoned");
        guard.update_attempts.push(payload.clone());
        let key = Self::tuple_key(identity);
        if !guard.records.contains_key(&key) {
            return Err(AppError::ChainGateway(
                "cannot update before attestFirst".to_string(),
            ));
        }

        let expected_nonce = guard.next_nonces.get(&key).copied().unwrap_or(0);
        if payload.nonce != expected_nonce {
            return Err(AppError::ChainGateway(format!(
                "invalid nonce for update: got {}, expected {}",
                payload.nonce, expected_nonce
            )));
        }
        let previous = guard
            .records
            .get(&key)
            .expect("record must exist if tuple is initialized");
        if payload.payload.attested_at_unix <= previous.attested_at_unix {
            return Err(AppError::ChainGateway(format!(
                "update timestamp must increase: got {}, previous {}",
                payload.payload.attested_at_unix, previous.attested_at_unix
            )));
        }
        if payload.deadline_unix <= payload.payload.attested_at_unix {
            return Err(AppError::ChainGateway(
                "update deadline must be after attested_at_unix".to_string(),
            ));
        }
        if guard.fail_next_update_submissions > 0 {
            guard.fail_next_update_submissions -= 1;
            return Err(AppError::ChainGateway(
                "simulated attestUpdate confirmation timeout".to_string(),
            ));
        }

        guard.counters.update_calls += 1;
        guard.sequence += 1;
        let sequence = guard.sequence;
        guard.records.insert(key.clone(), payload.payload.clone());
        guard.next_nonces.insert(key, expected_nonce + 1);
        Ok(ChainTxReceipt {
            tx_hash: Self::next_tx_hash(sequence),
            confirmed_at_unix: Self::now_unix(),
        })
    }
}

fn default_identity() -> IdentityTuple {
    IdentityTuple {
        validator_id: 73,
        validator_secp_pubkey:
            "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242".to_string(),
    }
}

fn version(tag: &str, commit: &str) -> MonadRpcVersion {
    MonadRpcVersion {
        monad_rpc_tag: tag.to_string(),
        monad_rpc_commit: commit.to_string(),
        raw_output_line: format!(
            "monad-rpc {{\"commit\":\"{}\",\"tag\":\"{}\",\"branch\":\"\",\"modified\":true}}",
            commit, tag
        ),
    }
}

fn payload(attested_at_unix: u64, tag: &str, commit: &str) -> VersionPayload {
    VersionPayload {
        attested_at_unix,
        monad_rpc_tag: tag.to_string(),
        monad_rpc_commit: commit.to_string(),
    }
}

fn unique_state_path(test_name: &str) -> PathBuf {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time should be monotonic after unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "validator-version-agent-{test_name}-{}-state.json",
        now
    ))
}
