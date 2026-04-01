use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use validator_version_agent::app::lifecycle::{
    IdentityProvider, PayloadSigner, process_release_framework_once,
};
use validator_version_agent::chain::contract_client::{
    ChainGateway, ChainTxReceipt, IdentityTuple,
};
use validator_version_agent::chain::signer::{SignatureBundle, Signer};
use validator_version_agent::chain::tx_builder::{SignedVersionPayload, VersionPayload};
use validator_version_agent::errors::AppError;
use validator_version_agent::release::policy::{ColorCode, PolicyFileReader, PolicyMode};
use validator_version_agent::release::queue::{
    ProblematicReleaseQueueStore, RELEASE_QUEUE_SCHEMA_VERSION, ReleaseMetadata, ReleasePayload,
    ReleaseQueueEntry, ReleaseQueueState, ReleaseQueueStatus, ReleaseQueueStore, ReleaseSignature,
    hash_release_payload,
};

const CONTRACT_ADDRESS: &str = "0x1111111111111111111111111111111111111111";
const CHAIN_ID: u64 = 10143;
const DEADLINE_WINDOW_SECS: u64 = 300;
const VALIDATOR_PRIVATE_KEY: &str =
    "0x4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49";

#[test]
fn enqueue_then_wait_exits_without_submission() {
    let ctx = test_context("wait-exit");
    write_policy_file(
        &ctx.policy_path,
        PolicyFileInput {
            updated_at: now_unix(),
            release_tag: "v1.0.0",
            release_hash: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            color_code: "red_silent",
            policy_mode: "immediate",
            ttl_hours: 0,
        },
    );

    let result = process_release_framework_once(
        &ctx.queue_store,
        &ctx.policy_reader,
        240,
        &ctx.identity_provider,
        &ctx.payload_signer,
        &ctx.chain_gateway,
        CONTRACT_ADDRESS,
        CHAIN_ID,
        DEADLINE_WINDOW_SECS,
    );
    assert!(result.is_ok(), "run should succeed: {result:?}");

    let queue = ctx
        .queue_store
        .load_or_default()
        .expect("queue should load");
    assert_eq!(queue.entries.len(), 1);
    assert_eq!(ctx.chain_gateway.counters().attest_calls, 0);
    assert_eq!(ctx.chain_gateway.counters().update_calls, 0);
}

#[test]
fn non_increasing_updated_at_skips_enqueue_and_dequeues_if_already_onchain() {
    let ctx = test_context("skip-enqueue-dequeue");
    let detected_at = 1_800_000_001;
    let head = signed_queue_entry(
        detected_at,
        "v1.0.1",
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        100,
        now_unix().saturating_sub(1),
        ColorCode::Green,
        PolicyMode::Immediate,
        0,
        &ctx.signer,
    );
    ctx.queue_store
        .save_atomic(&ReleaseQueueState {
            schema_version: RELEASE_QUEUE_SCHEMA_VERSION,
            entries: vec![head.clone()],
        })
        .expect("seed queue should succeed");
    ctx.chain_gateway.seed_record(
        &ctx.identity_provider.identity,
        VersionPayload {
            attested_at_unix: detected_at,
            monad_rpc_tag: head.payload.release_tag.clone(),
            monad_rpc_commit: head.payload.release_hash.clone(),
        },
    );

    write_policy_file(
        &ctx.policy_path,
        PolicyFileInput {
            updated_at: 100,
            release_tag: "v1.0.1",
            release_hash: "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            color_code: "green",
            policy_mode: "immediate",
            ttl_hours: 0,
        },
    );

    let result = process_release_framework_once(
        &ctx.queue_store,
        &ctx.policy_reader,
        240,
        &ctx.identity_provider,
        &ctx.payload_signer,
        &ctx.chain_gateway,
        CONTRACT_ADDRESS,
        CHAIN_ID,
        DEADLINE_WINDOW_SECS,
    );
    assert!(result.is_ok(), "run should succeed: {result:?}");

    let queue = ctx
        .queue_store
        .load_or_default()
        .expect("queue should load");
    assert!(queue.entries.is_empty(), "head must be safely dequeued");
    assert_eq!(ctx.chain_gateway.counters().attest_calls, 0);
    assert_eq!(ctx.chain_gateway.counters().update_calls, 0);
}

#[test]
fn strict_ordering_blocks_later_releasable_entries_when_head_is_waiting() {
    let ctx = test_context("strict-order");
    let head = signed_queue_entry(
        1_800_000_010,
        "v2.0.0",
        "cccccccccccccccccccccccccccccccccccccccc",
        200,
        now_unix().saturating_add(72 * 3600),
        ColorCode::RedSilent,
        PolicyMode::Immediate,
        0,
        &ctx.signer,
    );
    let second = signed_queue_entry(
        1_800_000_020,
        "v2.0.1",
        "dddddddddddddddddddddddddddddddddddddddd",
        201,
        now_unix().saturating_sub(1),
        ColorCode::Green,
        PolicyMode::Immediate,
        0,
        &ctx.signer,
    );
    ctx.queue_store
        .save_atomic(&ReleaseQueueState {
            schema_version: RELEASE_QUEUE_SCHEMA_VERSION,
            entries: vec![head, second],
        })
        .expect("seed queue should succeed");

    write_policy_file(
        &ctx.policy_path,
        PolicyFileInput {
            updated_at: 201,
            release_tag: "v2.0.1",
            release_hash: "dddddddddddddddddddddddddddddddddddddddd",
            color_code: "green",
            policy_mode: "immediate",
            ttl_hours: 0,
        },
    );

    let result = process_release_framework_once(
        &ctx.queue_store,
        &ctx.policy_reader,
        240,
        &ctx.identity_provider,
        &ctx.payload_signer,
        &ctx.chain_gateway,
        CONTRACT_ADDRESS,
        CHAIN_ID,
        DEADLINE_WINDOW_SECS,
    );
    assert!(result.is_ok(), "run should succeed: {result:?}");

    let queue = ctx
        .queue_store
        .load_or_default()
        .expect("queue should load");
    assert_eq!(queue.entries.len(), 2, "queue order must remain unchanged");
    assert_eq!(ctx.chain_gateway.counters().attest_calls, 0);
    assert_eq!(ctx.chain_gateway.counters().update_calls, 0);
}

#[test]
fn releasable_head_is_submitted_and_next_waiting_head_stops_run() {
    let ctx = test_context("submit-then-stop");
    let now = now_unix();
    let first = signed_queue_entry(
        now.saturating_sub(120),
        "v3.0.0",
        "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        300,
        now.saturating_sub(1),
        ColorCode::Green,
        PolicyMode::Immediate,
        0,
        &ctx.signer,
    );
    let second = signed_queue_entry(
        now.saturating_sub(60),
        "v3.0.1",
        "ffffffffffffffffffffffffffffffffffffffff",
        301,
        now.saturating_add(24 * 3600),
        ColorCode::Red,
        PolicyMode::Hold,
        24,
        &ctx.signer,
    );
    ctx.queue_store
        .save_atomic(&ReleaseQueueState {
            schema_version: RELEASE_QUEUE_SCHEMA_VERSION,
            entries: vec![first, second.clone()],
        })
        .expect("seed queue should succeed");

    write_policy_file(
        &ctx.policy_path,
        PolicyFileInput {
            updated_at: 301,
            release_tag: "v3.0.1",
            release_hash: "ffffffffffffffffffffffffffffffffffffffff",
            color_code: "red",
            policy_mode: "hold",
            ttl_hours: 24,
        },
    );

    let result = process_release_framework_once(
        &ctx.queue_store,
        &ctx.policy_reader,
        240,
        &ctx.identity_provider,
        &ctx.payload_signer,
        &ctx.chain_gateway,
        CONTRACT_ADDRESS,
        CHAIN_ID,
        DEADLINE_WINDOW_SECS,
    );
    assert!(result.is_ok(), "run should succeed: {result:?}");

    let queue = ctx
        .queue_store
        .load_or_default()
        .expect("queue should load");
    assert_eq!(queue.entries.len(), 1);
    assert_eq!(
        queue.entries[0].payload.release_tag,
        second.payload.release_tag
    );
    assert_eq!(ctx.chain_gateway.counters().attest_calls, 1);
    assert_eq!(ctx.chain_gateway.counters().update_calls, 0);
}

#[test]
fn tampered_head_with_matching_policy_updated_at_is_rebuilt_and_submitted() {
    let ctx = test_context("integrity-rebuild-submit");
    let detected_at = now_unix().saturating_sub(120);
    let mut head = signed_queue_entry(
        detected_at,
        "v4.0.0",
        "1212121212121212121212121212121212121212",
        detected_at,
        now_unix().saturating_sub(1),
        ColorCode::Green,
        PolicyMode::Immediate,
        0,
        &ctx.signer,
    );
    head.payload_hash = "0xdeadbeef".to_string();
    ctx.queue_store
        .save_atomic(&ReleaseQueueState {
            schema_version: RELEASE_QUEUE_SCHEMA_VERSION,
            entries: vec![head],
        })
        .expect("seed queue should succeed");

    write_policy_file(
        &ctx.policy_path,
        PolicyFileInput {
            updated_at: detected_at,
            release_tag: "v4.0.0",
            release_hash: "1212121212121212121212121212121212121212",
            color_code: "green",
            policy_mode: "immediate",
            ttl_hours: 0,
        },
    );

    let result = process_release_framework_once(
        &ctx.queue_store,
        &ctx.policy_reader,
        240,
        &ctx.identity_provider,
        &ctx.payload_signer,
        &ctx.chain_gateway,
        CONTRACT_ADDRESS,
        CHAIN_ID,
        DEADLINE_WINDOW_SECS,
    );
    assert!(result.is_ok(), "run should succeed: {result:?}");

    let queue = ctx
        .queue_store
        .load_or_default()
        .expect("queue should load");
    assert!(queue.entries.is_empty(), "repaired head must be dequeued");
    assert_eq!(ctx.chain_gateway.counters().attest_calls, 1);
    assert_eq!(ctx.chain_gateway.counters().update_calls, 0);
}

#[test]
fn tampered_waiting_head_with_matching_policy_updated_at_is_rebuilt_then_waits() {
    let ctx = test_context("integrity-rebuild-wait");
    let detected_at = now_unix();
    let mut head = signed_queue_entry(
        detected_at,
        "v4.1.0",
        "3434343434343434343434343434343434343434",
        detected_at,
        now_unix().saturating_add(24 * 3600),
        ColorCode::RedSilent,
        PolicyMode::Immediate,
        0,
        &ctx.signer,
    );
    head.payload_hash = "0xdeadbeef".to_string();
    ctx.queue_store
        .save_atomic(&ReleaseQueueState {
            schema_version: RELEASE_QUEUE_SCHEMA_VERSION,
            entries: vec![head],
        })
        .expect("seed queue should succeed");

    write_policy_file(
        &ctx.policy_path,
        PolicyFileInput {
            updated_at: detected_at,
            release_tag: "v4.1.0",
            release_hash: "3434343434343434343434343434343434343434",
            color_code: "red_silent",
            policy_mode: "immediate",
            ttl_hours: 0,
        },
    );

    let result = process_release_framework_once(
        &ctx.queue_store,
        &ctx.policy_reader,
        240,
        &ctx.identity_provider,
        &ctx.payload_signer,
        &ctx.chain_gateway,
        CONTRACT_ADDRESS,
        CHAIN_ID,
        DEADLINE_WINDOW_SECS,
    );
    assert!(result.is_ok(), "run should succeed: {result:?}");

    let queue = ctx
        .queue_store
        .load_or_default()
        .expect("queue should load");
    assert_eq!(
        queue.entries.len(),
        1,
        "entry should remain queued while waiting"
    );
    assert_ne!(
        queue.entries[0].payload_hash.to_ascii_lowercase(),
        "0xdeadbeef",
        "tampered hash must be repaired before wait-exit"
    );
    assert_eq!(ctx.chain_gateway.counters().attest_calls, 0);
    assert_eq!(ctx.chain_gateway.counters().update_calls, 0);
}

#[test]
fn tampered_head_with_nonmatching_policy_updated_at_is_quarantined_and_removed() {
    let ctx = test_context("integrity-fail");
    let detected_at = now_unix().saturating_sub(100);
    let mut head = signed_queue_entry(
        detected_at,
        "v4.2.0",
        "5656565656565656565656565656565656565656",
        detected_at,
        now_unix().saturating_sub(1),
        ColorCode::Green,
        PolicyMode::Immediate,
        0,
        &ctx.signer,
    );
    head.payload_hash = "0xdeadbeef".to_string();
    let corrupted_head = head.clone();
    ctx.queue_store
        .save_atomic(&ReleaseQueueState {
            schema_version: RELEASE_QUEUE_SCHEMA_VERSION,
            entries: vec![head],
        })
        .expect("seed queue should succeed");

    write_policy_file(
        &ctx.policy_path,
        PolicyFileInput {
            updated_at: detected_at.saturating_sub(1),
            release_tag: "v4.2.0",
            release_hash: "5656565656565656565656565656565656565656",
            color_code: "green",
            policy_mode: "immediate",
            ttl_hours: 0,
        },
    );

    let result = process_release_framework_once(
        &ctx.queue_store,
        &ctx.policy_reader,
        240,
        &ctx.identity_provider,
        &ctx.payload_signer,
        &ctx.chain_gateway,
        CONTRACT_ADDRESS,
        CHAIN_ID,
        DEADLINE_WINDOW_SECS,
    );
    assert!(
        result.is_ok(),
        "non-matching updated_at must quarantine and continue: {result:?}"
    );

    let queue = ctx
        .queue_store
        .load_or_default()
        .expect("queue should load");
    assert!(queue.entries.is_empty(), "corrupted head must be removed");

    let problematic = ctx
        .problematic_store
        .load_or_default()
        .expect("problematic queue should load");
    assert_eq!(problematic.entries.len(), 1);
    let quarantined = &problematic.entries[0];
    assert_eq!(
        quarantined.secp_pub_key.to_ascii_lowercase(),
        ctx.identity_provider
            .identity
            .validator_secp_pubkey
            .to_ascii_lowercase()
    );
    assert_eq!(quarantined.payload, corrupted_head.payload);
    assert_eq!(quarantined.payload_hash, corrupted_head.payload_hash);
    assert_eq!(quarantined.signature, corrupted_head.signature);
    assert_eq!(quarantined.metadata, corrupted_head.metadata);
    assert_eq!(quarantined.status, corrupted_head.status);
    assert!(
        quarantined
            .integrity_error
            .contains("payload hash mismatch"),
        "integrity reason must be preserved"
    );

    assert_eq!(ctx.chain_gateway.counters().attest_calls, 0);
    assert_eq!(ctx.chain_gateway.counters().update_calls, 0);
}

#[derive(Debug)]
struct TestContext {
    policy_path: PathBuf,
    queue_store: ReleaseQueueStore,
    problematic_store: ProblematicReleaseQueueStore,
    policy_reader: PolicyFileReader,
    identity_provider: StaticIdentityProvider,
    payload_signer: StaticPayloadSigner,
    chain_gateway: InMemoryChainGateway,
    signer: Signer,
}

fn test_context(test_name: &str) -> TestContext {
    let base = std::env::temp_dir().join(format!(
        "validator-version-agent-release-framework-{test_name}-{}",
        now_unix()
    ));
    std::fs::create_dir_all(&base).expect("temp dir should be created");
    let policy_path = base.join("update-policy.json");
    let queue_path = base.join("release-queue.json");
    let queue_store = ReleaseQueueStore::new(queue_path);
    let problematic_store = queue_store.problematic_entries_store();

    let identity = IdentityTuple {
        validator_id: 73,
        validator_secp_pubkey: derive_compressed_pubkey_hex(VALIDATOR_PRIVATE_KEY),
    };
    let signer = Signer::from_private_key_hex(VALIDATOR_PRIVATE_KEY)
        .expect("validator private key should be valid");

    TestContext {
        policy_path: policy_path.clone(),
        queue_store,
        problematic_store,
        policy_reader: PolicyFileReader::new(policy_path),
        identity_provider: StaticIdentityProvider { identity },
        payload_signer: StaticPayloadSigner {
            private_key_hex: VALIDATOR_PRIVATE_KEY.to_string(),
        },
        chain_gateway: InMemoryChainGateway::default(),
        signer,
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
struct StaticPayloadSigner {
    private_key_hex: String,
}

impl PayloadSigner for StaticPayloadSigner {
    fn sign_digest_for_identity(
        &self,
        _identity: &IdentityTuple,
        digest_hex: &str,
    ) -> Result<SignatureBundle, AppError> {
        let signer = Signer::from_private_key_hex(&self.private_key_hex)?;
        signer.sign_digest(digest_hex)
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

    fn next_tx_hash(sequence: u64) -> String {
        format!("0x{:064x}", sequence)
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

        guard.counters.attest_calls += 1;
        guard.sequence += 1;
        let sequence = guard.sequence;
        guard.records.insert(key.clone(), payload.payload.clone());
        guard.next_nonces.insert(key, expected_nonce + 1);
        Ok(ChainTxReceipt {
            tx_hash: Self::next_tx_hash(sequence),
            confirmed_at_unix: now_unix(),
        })
    }

    fn submit_version_update(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError> {
        let mut guard = self.state.lock().expect("mutex poisoned");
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

        guard.counters.update_calls += 1;
        guard.sequence += 1;
        let sequence = guard.sequence;
        guard.records.insert(key.clone(), payload.payload.clone());
        guard.next_nonces.insert(key, expected_nonce + 1);
        Ok(ChainTxReceipt {
            tx_hash: Self::next_tx_hash(sequence),
            confirmed_at_unix: now_unix(),
        })
    }
}

struct PolicyFileInput<'a> {
    updated_at: u64,
    release_tag: &'a str,
    release_hash: &'a str,
    color_code: &'a str,
    policy_mode: &'a str,
    ttl_hours: u64,
}

fn write_policy_file(path: &Path, input: PolicyFileInput<'_>) {
    let json = serde_json::json!({
        "schema_version": 1,
        "release_tag": input.release_tag,
        "release_hash": input.release_hash,
        "color_code": input.color_code,
        "policy_mode": input.policy_mode,
        "ttl_hours": input.ttl_hours,
        "updated_at": input.updated_at.to_string(),
    });
    std::fs::write(
        path,
        serde_json::to_vec_pretty(&json).expect("json should serialize"),
    )
    .expect("policy file should be written");
}

fn signed_queue_entry(
    detected_at: u64,
    release_tag: &str,
    release_hash: &str,
    updated_at: u64,
    release_at_unix: u64,
    color_code: ColorCode,
    policy_mode: PolicyMode,
    ttl_hours: u64,
    signer: &Signer,
) -> ReleaseQueueEntry {
    let payload = ReleasePayload {
        detected_at,
        release_tag: release_tag.to_string(),
        release_hash: release_hash.to_string(),
    };
    let payload_hash = hash_release_payload(&payload).expect("payload hash should build");
    let signature = signer
        .sign_digest(&payload_hash)
        .expect("payload hash should be signed");

    ReleaseQueueEntry {
        payload,
        payload_hash,
        signature: ReleaseSignature {
            signature_hex: signature.signature_hex,
            signature_v: signature.v,
        },
        metadata: ReleaseMetadata {
            updated_at,
            color_code,
            policy_mode,
            requested_ttl_hours: ttl_hours,
            effective_ttl_hours: ttl_hours,
            release_at_unix,
            ttl_cap_hours: 240,
        },
        status: ReleaseQueueStatus::Queued,
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time should be monotonic after unix epoch")
        .as_secs()
}

fn derive_compressed_pubkey_hex(private_key_hex: &str) -> String {
    let normalized = private_key_hex.trim().trim_start_matches("0x");
    let decoded = hex::decode(normalized).expect("private key hex should decode");
    let private_key: [u8; 32] = decoded
        .as_slice()
        .try_into()
        .expect("private key should be 32 bytes");
    let secret_key =
        secp256k1::SecretKey::from_byte_array(private_key).expect("secret key should be valid");
    let secp = secp256k1::Secp256k1::new();
    let pubkey = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    format!("0x{}", hex::encode(pubkey.serialize()))
}
