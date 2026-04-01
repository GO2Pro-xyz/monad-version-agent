use crate::chain::contract_client::{
    ChainGateway, EthereumContractGateway, IdentityTuple, MockChainGateway,
};
use crate::chain::signer::{SignatureBundle, Signer};
use crate::chain::tx_builder::{
    SignedVersionPayload, VersionPayload, build_attestation_digest_hex,
};
use crate::config::env::{AgentConfig, ChainGatewayMode, PolicySourceMode};
use crate::errors::AppError;
use crate::keystore::recover::KeystoreRecoverer;
use crate::release::policy::{
    PolicyDecision, PolicyFileReader, UpdatePolicy, evaluate_wait_policy,
};
use crate::release::queue::{
    ProblematicReleaseQueueEntry, ReleaseMetadata, ReleasePayload, ReleaseQueueEntry,
    ReleaseQueueState, ReleaseQueueStatus, ReleaseQueueStore, ReleaseSignature,
    hash_release_payload, verify_release_queue_entry_integrity,
};
use crate::staking::precompile_client::StakingPrecompileClient;
use crate::staking::validator_lookup::ValidatorLookupService;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

pub trait IdentityProvider {
    fn resolve_identity(&self) -> Result<IdentityTuple, AppError>;
}

pub trait PayloadSigner {
    fn sign_digest_for_identity(
        &self,
        identity: &IdentityTuple,
        digest_hex: &str,
    ) -> Result<SignatureBundle, AppError>;
}

pub struct ConfigIdentityProvider {
    validator_id: u64,
    keystore_path: std::path::PathBuf,
    keystore_password: String,
    keystore_recoverer: KeystoreRecoverer,
    lookup_service: ValidatorLookupService,
}

impl ConfigIdentityProvider {
    pub fn new(
        validator_id: u64,
        keystore_path: std::path::PathBuf,
        keystore_password: String,
        keystore_recoverer: KeystoreRecoverer,
        lookup_service: ValidatorLookupService,
    ) -> Self {
        Self {
            validator_id,
            keystore_path,
            keystore_password,
            keystore_recoverer,
            lookup_service,
        }
    }
}

impl IdentityProvider for ConfigIdentityProvider {
    fn resolve_identity(&self) -> Result<IdentityTuple, AppError> {
        let recovered = self
            .keystore_recoverer
            .recover_secp_pubkey(&self.keystore_path, &self.keystore_password)?;

        let resolved_validator_id = if self
            .lookup_service
            .validate_mapping(self.validator_id, &recovered.compressed_pubkey)?
        {
            self.validator_id
        } else {
            warn!(
                "cached validator_id={} does not match current keystore secp pubkey, resolving validator_id from staking",
                self.validator_id
            );
            self.lookup_service
                .resolve_validator_id(&recovered.compressed_pubkey, Some(self.validator_id))?
        };

        Ok(IdentityTuple {
            validator_id: resolved_validator_id,
            validator_secp_pubkey: recovered.compressed_pubkey,
        })
    }
}

pub struct KeystorePayloadSigner {
    keystore_path: std::path::PathBuf,
    keystore_password: String,
    keystore_recoverer: KeystoreRecoverer,
}

impl KeystorePayloadSigner {
    pub fn new(
        keystore_path: std::path::PathBuf,
        keystore_password: String,
        keystore_recoverer: KeystoreRecoverer,
    ) -> Self {
        Self {
            keystore_path,
            keystore_password,
            keystore_recoverer,
        }
    }
}

impl PayloadSigner for KeystorePayloadSigner {
    fn sign_digest_for_identity(
        &self,
        identity: &IdentityTuple,
        digest_hex: &str,
    ) -> Result<SignatureBundle, AppError> {
        let material = self
            .keystore_recoverer
            .recover_secp_material(&self.keystore_path, &self.keystore_password)?;

        if normalize_hex(&material.compressed_pubkey)
            != normalize_hex(&identity.validator_secp_pubkey)
        {
            return Err(AppError::IdentityMappingMismatch {
                validator_id: identity.validator_id,
                secp_pubkey: identity.validator_secp_pubkey.clone(),
            });
        }

        let signer = Signer::from_private_key_hex(&material.private_key_hex)?;
        signer.sign_digest(digest_hex)
    }
}

pub fn run() -> Result<(), AppError> {
    let config = AgentConfig::load()?;
    info!(
        "starting validator version agent one-shot release processing (rpc={})",
        config.resolved_rpc_endpoint(),
    );
    info!(
        "configured contract target: {}",
        config.version_registry_contract_address
    );
    info!(
        "node.toml path for chain_id discovery: {}",
        config.node_toml_path.display()
    );
    info!(
        "bootstrap state path: {}",
        config.bootstrap_state_path.display()
    );
    info!(
        "policy source mode: {}",
        policy_source_name(config.policy_source_mode)
    );
    info!(
        "update policy path: {}",
        config.update_policy_path.display()
    );
    info!(
        "release queue path: {}",
        config.release_queue_path.display()
    );
    info!("ttl cap (hours): {}", config.release_ttl_cap_hours);
    info!("configured chain_id: {}", config.chain_id);
    info!("configured validator_id: {}", config.validator_id);
    info!(
        "configured validator secp pubkey: {}",
        config.validator_secp_pubkey
    );
    info!(
        "confirmation timeout configured to {}s",
        config.confirmation_timeout_secs
    );
    info!(
        "attestation deadline window configured to {}s",
        config.attestation_deadline_window_secs
    );
    info!(
        "tx sender private key is configured (length={} chars)",
        config.tx_sender_private_key.len()
    );

    let keystore_recoverer = KeystoreRecoverer::new(config.validator_keystore_binary.clone());
    let staking_client = StakingPrecompileClient::new(config.resolved_rpc_endpoint().to_string());
    let lookup_service = ValidatorLookupService::new(staking_client);
    let identity_provider = ConfigIdentityProvider::new(
        config.validator_id,
        config.validator_keystore_path.clone(),
        config.validator_keystore_password.clone(),
        keystore_recoverer,
        lookup_service,
    );
    let payload_signer = KeystorePayloadSigner::new(
        config.validator_keystore_path.clone(),
        config.validator_keystore_password.clone(),
        KeystoreRecoverer::new(config.validator_keystore_binary.clone()),
    );
    let chain_gateway: Box<dyn ChainGateway> = match config.chain_gateway_mode {
        ChainGatewayMode::Mock => {
            info!("using chain gateway mode: mock");
            Box::new(MockChainGateway::new(config.mock_chain_state_path.clone()))
        }
        ChainGatewayMode::Rpc => {
            info!(
                "using chain gateway mode: rpc (abi_path={})",
                config.registry_abi_path.display()
            );
            Box::new(EthereumContractGateway::new(
                config.resolved_rpc_endpoint(),
                &config.version_registry_contract_address,
                &config.tx_sender_private_key,
                config.chain_id,
                &config.registry_abi_path,
                config.registry_method_config.clone(),
                config.confirmation_timeout_secs,
            )?)
        }
    };

    let queue_store = ReleaseQueueStore::new(config.release_queue_path.clone());
    let policy_reader = match config.policy_source_mode {
        PolicySourceMode::Installer => PolicyFileReader::new(config.update_policy_path.clone()),
    };

    process_release_framework_once(
        &queue_store,
        &policy_reader,
        config.release_ttl_cap_hours,
        &identity_provider,
        &payload_signer,
        chain_gateway.as_ref(),
        &config.version_registry_contract_address,
        config.chain_id,
        config.attestation_deadline_window_secs,
    )?;

    info!("validator version agent run finished");
    Ok(())
}

fn policy_source_name(mode: PolicySourceMode) -> &'static str {
    match mode {
        PolicySourceMode::Installer => "installer",
    }
}

pub fn process_release_framework_once(
    queue_store: &ReleaseQueueStore,
    policy_reader: &PolicyFileReader,
    ttl_cap_hours: u64,
    identity_provider: &dyn IdentityProvider,
    payload_signer: &dyn PayloadSigner,
    chain_gateway: &dyn ChainGateway,
    contract_address: &str,
    chain_id: u64,
    attestation_deadline_window_secs: u64,
) -> Result<(), AppError> {
    let identity = identity_provider.resolve_identity()?;
    info!(
        "validated identity tuple: validator_id={}, secp_pubkey={}",
        identity.validator_id, identity.validator_secp_pubkey
    );

    let mut queue_state = queue_store.load_or_default()?;
    let policy = policy_reader.read()?;
    let policy_decision = evaluate_wait_policy(&policy, ttl_cap_hours)?;

    let last_updated_at = queue_state
        .entries
        .last()
        .map(|entry| entry.metadata.updated_at)
        .unwrap_or(0);

    if policy.updated_at > last_updated_at {
        let frozen_entry = freeze_entry_from_policy(
            &policy,
            &policy_decision,
            ttl_cap_hours,
            &identity,
            payload_signer,
        )?;
        queue_state.entries.push(frozen_entry);

        queue_store.save_atomic(&queue_state)?;
        info!(
            "enqueued release record: queue_len={} updated_at={} release_at_unix={} effective_ttl_hours={}",
            queue_state.entries.len(),
            policy.updated_at,
            policy_decision.release_at_unix,
            policy_decision.effective_ttl_hours
        );
    } else {
        info!(
            "skipping enqueue: policy.updated_at={} is not greater than queue tail updated_at={}",
            policy.updated_at, last_updated_at
        );
    }

    process_queue_head_to_tail(
        &mut queue_state,
        queue_store,
        &policy,
        &policy_decision,
        ttl_cap_hours,
        payload_signer,
        chain_gateway,
        &identity,
        contract_address,
        chain_id,
        attestation_deadline_window_secs,
    )
}

fn process_queue_head_to_tail(
    queue_state: &mut ReleaseQueueState,
    queue_store: &ReleaseQueueStore,
    policy: &UpdatePolicy,
    policy_decision: &PolicyDecision,
    ttl_cap_hours: u64,
    payload_signer: &dyn PayloadSigner,
    chain_gateway: &dyn ChainGateway,
    identity: &IdentityTuple,
    contract_address: &str,
    chain_id: u64,
    attestation_deadline_window_secs: u64,
) -> Result<(), AppError> {
    loop {
        let Some(head) = queue_state.entries.first().cloned() else {
            info!("run outcome=noop reason=release_queue_empty");
            return Ok(());
        };

        if let Err(error) = verify_release_queue_entry_integrity(&head, identity) {
            let computed_payload_hash = hash_release_payload(&head.payload)?;
            let payload_hash_mismatch =
                normalize_hex(&computed_payload_hash) != normalize_hex(&head.payload_hash);
            if payload_hash_mismatch && policy.updated_at == head.payload.detected_at {
                warn!(
                    "detected payload hash mismatch for queue head with matching policy.updated_at={}, rebuilding head entry from policy",
                    policy.updated_at
                );
                let rebuilt_head = freeze_entry_from_policy(
                    policy,
                    policy_decision,
                    ttl_cap_hours,
                    identity,
                    payload_signer,
                )?;
                // Replace corrupted head in-place: insert rebuilt value, then drop bad one.
                queue_state.entries.insert(0, rebuilt_head);
                queue_state.entries.remove(1);
                queue_store.save_atomic(queue_state)?;
                continue;
            }
            if payload_hash_mismatch && policy.updated_at != head.payload.detected_at {
                let problematic_store = queue_store.problematic_entries_store();
                problematic_store.append(ProblematicReleaseQueueEntry {
                    secp_pub_key: identity.validator_secp_pubkey.clone(),
                    payload: head.payload.clone(),
                    payload_hash: head.payload_hash.clone(),
                    signature: head.signature.clone(),
                    metadata: head.metadata.clone(),
                    status: head.status.clone(),
                    integrity_error: error.to_string(),
                })?;
                warn!(
                    "quarantined queue head after payload hash mismatch with non-matching policy.updated_at (policy.updated_at={}, queue_head_detected_at={}); removing head and continuing",
                    policy.updated_at, head.payload.detected_at
                );
                queue_state.entries.remove(0);
                queue_store.save_atomic(queue_state)?;
                continue;
            }
            return Err(error);
        }

        let desired_payload = queued_payload_to_chain_payload(&head);
        let chain_state = fetch_chain_tuple_state(chain_gateway, identity)?;
        log_chain_state("queue-head", &chain_state);
        if let Some(onchain_latest) = chain_state.latest.as_ref() {
            if payload_matches_payload(&desired_payload, onchain_latest) {
                info!(
                    "safe dequeue: queue head already confirmed on-chain (detected_at={}, tag={}, hash={})",
                    head.payload.detected_at, head.payload.release_tag, head.payload.release_hash
                );
                queue_state.entries.remove(0);
                queue_store.save_atomic(queue_state)?;
                continue;
            }
        }

        let now_unix = now_unix()?;
        if now_unix < head.metadata.release_at_unix {
            info!(
                "run outcome=waiting reason=ttl_not_elapsed now_unix={} release_at_unix={} queue_head_updated_at={}",
                now_unix, head.metadata.release_at_unix, head.metadata.updated_at
            );
            return Ok(());
        }

        let submit_outcome = submit_queue_payload_with_safe_retry(
            payload_signer,
            chain_gateway,
            identity,
            desired_payload.clone(),
            contract_address,
            chain_id,
            attestation_deadline_window_secs,
        )?;

        match submit_outcome {
            SyncSubmitOutcome::Submitted {
                payload,
                tx_hash,
                action,
            } => info!(
                "queue head submitted action={} tx_hash={} detected_at={} tag={} hash={}",
                action_name(action),
                tx_hash,
                payload.attested_at_unix,
                payload.monad_rpc_tag,
                payload.monad_rpc_commit
            ),
            SyncSubmitOutcome::Reconciled { payload } => info!(
                "queue head reconciled as already on-chain (detected_at={}, tag={}, hash={})",
                payload.attested_at_unix, payload.monad_rpc_tag, payload.monad_rpc_commit
            ),
        }

        let refreshed_chain_state = fetch_chain_tuple_state(chain_gateway, identity)?;
        if let Some(onchain_latest) = refreshed_chain_state.latest.as_ref() {
            if payload_matches_payload(&desired_payload, onchain_latest) {
                info!(
                    "safe dequeue after on-chain confirmation (detected_at={}, tag={}, hash={})",
                    desired_payload.attested_at_unix,
                    desired_payload.monad_rpc_tag,
                    desired_payload.monad_rpc_commit
                );
                queue_state.entries.remove(0);
                queue_store.save_atomic(queue_state)?;
                continue;
            }
        }

        warn!(
            "run outcome=warning-exit reason=onchain_confirmation_missing_for_queue_head detected_at={} tag={} hash={}",
            desired_payload.attested_at_unix,
            desired_payload.monad_rpc_tag,
            desired_payload.monad_rpc_commit
        );
        return Ok(());
    }
}

fn queued_payload_to_chain_payload(entry: &ReleaseQueueEntry) -> VersionPayload {
    VersionPayload {
        attested_at_unix: entry.payload.detected_at,
        monad_rpc_tag: entry.payload.release_tag.clone(),
        monad_rpc_commit: entry.payload.release_hash.clone(),
    }
}

fn payload_matches_payload(left: &VersionPayload, right: &VersionPayload) -> bool {
    left.attested_at_unix == right.attested_at_unix
        && left.monad_rpc_tag == right.monad_rpc_tag
        && left.monad_rpc_commit == right.monad_rpc_commit
}

#[derive(Debug, Clone)]
struct ChainTupleState {
    is_attested: bool,
    next_nonce: u64,
    latest: Option<VersionPayload>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncAction {
    AttestFirst,
    Update,
}

#[derive(Debug, Clone)]
enum SyncSubmitOutcome {
    Submitted {
        payload: VersionPayload,
        tx_hash: String,
        action: SyncAction,
    },
    Reconciled {
        payload: VersionPayload,
    },
}

fn submit_queue_payload_with_safe_retry(
    payload_signer: &dyn PayloadSigner,
    chain_gateway: &dyn ChainGateway,
    identity: &IdentityTuple,
    desired_payload: VersionPayload,
    contract_address: &str,
    chain_id: u64,
    attestation_deadline_window_secs: u64,
) -> Result<SyncSubmitOutcome, AppError> {
    let initial_chain_state = fetch_chain_tuple_state(chain_gateway, identity)?;
    if let Some(onchain_latest) = initial_chain_state.latest.as_ref() {
        if payload_matches_payload(&desired_payload, onchain_latest) {
            return Ok(SyncSubmitOutcome::Reconciled {
                payload: onchain_latest.clone(),
            });
        }
    }

    validate_attested_at_unix(&desired_payload, initial_chain_state.latest.as_ref())?;

    submit_with_safe_retry(
        payload_signer,
        chain_gateway,
        identity,
        desired_payload,
        initial_chain_state,
        contract_address,
        chain_id,
        attestation_deadline_window_secs,
    )
}

fn submit_with_safe_retry(
    payload_signer: &dyn PayloadSigner,
    chain_gateway: &dyn ChainGateway,
    identity: &IdentityTuple,
    desired_payload: VersionPayload,
    initial_chain_state: ChainTupleState,
    contract_address: &str,
    chain_id: u64,
    attestation_deadline_window_secs: u64,
) -> Result<SyncSubmitOutcome, AppError> {
    let initial_action = action_for_chain_state(&initial_chain_state);
    let initial_signed = sign_payload(
        payload_signer,
        identity,
        desired_payload.clone(),
        contract_address,
        chain_id,
        initial_chain_state.next_nonce,
        attestation_deadline_window_secs,
        None,
    )?;
    info!(
        "submitting {} attempt: nonce={}, deadline_unix={}, attested_at_unix={}",
        action_name(initial_action),
        initial_signed.nonce,
        initial_signed.deadline_unix,
        initial_signed.payload.attested_at_unix
    );

    match submit_signed(chain_gateway, identity, initial_action, &initial_signed) {
        Ok(receipt) => {
            info!(
                "{} attempt confirmed on first submission: tx_hash={}",
                action_name(initial_action),
                receipt.tx_hash
            );
            Ok(SyncSubmitOutcome::Submitted {
                payload: desired_payload,
                tx_hash: receipt.tx_hash,
                action: initial_action,
            })
        }
        Err(first_error) => {
            warn!(
                "submission failed for validator_id={}, reconciling chain state before retry: {}",
                identity.validator_id, first_error
            );
            let refreshed_chain_state = fetch_chain_tuple_state(chain_gateway, identity)?;
            log_chain_state("refreshed-after-first-failure", &refreshed_chain_state);
            if let Some(onchain_latest) = refreshed_chain_state.latest.as_ref() {
                if payload_matches_payload(&desired_payload, onchain_latest) {
                    info!(
                        "target version already present on-chain after first submission failure; skipping resend"
                    );
                    return Ok(SyncSubmitOutcome::Reconciled {
                        payload: onchain_latest.clone(),
                    });
                }
            }

            validate_attested_at_unix(&desired_payload, refreshed_chain_state.latest.as_ref())?;
            let retry_action = action_for_chain_state(&refreshed_chain_state);
            let retry_signed = sign_payload(
                payload_signer,
                identity,
                desired_payload.clone(),
                contract_address,
                chain_id,
                refreshed_chain_state.next_nonce,
                attestation_deadline_window_secs,
                Some(initial_signed.deadline_unix),
            )?;
            info!(
                "retrying {} with refreshed nonce={}, refreshed deadline_unix={}, stable attested_at_unix={}",
                action_name(retry_action),
                retry_signed.nonce,
                retry_signed.deadline_unix,
                retry_signed.payload.attested_at_unix
            );

            match submit_signed(chain_gateway, identity, retry_action, &retry_signed) {
                Ok(receipt) => {
                    info!(
                        "{} retry confirmed: tx_hash={}",
                        action_name(retry_action),
                        receipt.tx_hash
                    );
                    Ok(SyncSubmitOutcome::Submitted {
                        payload: desired_payload,
                        tx_hash: receipt.tx_hash,
                        action: retry_action,
                    })
                }
                Err(second_error) => {
                    let final_chain_state = fetch_chain_tuple_state(chain_gateway, identity)?;
                    log_chain_state("final-after-retry-failure", &final_chain_state);
                    if let Some(onchain_latest) = final_chain_state.latest.as_ref() {
                        if payload_matches_payload(&desired_payload, onchain_latest) {
                            info!(
                                "target version appeared on-chain after retry failure; skipping further resend"
                            );
                            return Ok(SyncSubmitOutcome::Reconciled {
                                payload: onchain_latest.clone(),
                            });
                        }
                    }

                    warn!(
                        "run outcome=warning-exit reason=submission_failed_after_safe_retry validator_id={} first_error={} second_error={}",
                        identity.validator_id, first_error, second_error
                    );
                    Err(AppError::ChainGateway(format!(
                        "submission failed after safe retry: first_error={first_error}; second_error={second_error}"
                    )))
                }
            }
        }
    }
}

fn fetch_chain_tuple_state(
    chain_gateway: &dyn ChainGateway,
    identity: &IdentityTuple,
) -> Result<ChainTupleState, AppError> {
    let is_attested = chain_gateway.is_attest_first_done(identity)?;
    let next_nonce = chain_gateway.get_next_nonce(identity)?;
    let latest = if is_attested {
        Some(chain_gateway.get_latest_version(identity)?.ok_or_else(|| {
            AppError::ChainGateway(
                "attestFirst is done, but no latest version record returned".to_string(),
            )
        })?)
    } else {
        None
    };

    Ok(ChainTupleState {
        is_attested,
        next_nonce,
        latest,
    })
}

fn sign_payload(
    payload_signer: &dyn PayloadSigner,
    identity: &IdentityTuple,
    payload: VersionPayload,
    contract_address: &str,
    chain_id: u64,
    nonce: u64,
    attestation_deadline_window_secs: u64,
    previous_deadline_unix: Option<u64>,
) -> Result<SignedVersionPayload, AppError> {
    let base_deadline_unix = now_unix()?
        .checked_add(attestation_deadline_window_secs)
        .ok_or_else(|| AppError::ChainGateway("attestation deadline overflow".to_string()))?;
    let deadline_unix = if let Some(previous_deadline_unix) = previous_deadline_unix {
        let minimum_next_deadline = previous_deadline_unix
            .checked_add(1)
            .ok_or_else(|| AppError::ChainGateway("deadline increment overflow".to_string()))?;
        base_deadline_unix.max(minimum_next_deadline)
    } else {
        base_deadline_unix
    };
    let digest_hex = build_attestation_digest_hex(
        identity,
        &payload,
        contract_address,
        chain_id,
        nonce,
        deadline_unix,
    )?;
    let signature = payload_signer.sign_digest_for_identity(identity, &digest_hex)?;

    Ok(SignedVersionPayload {
        payload,
        nonce,
        deadline_unix,
        digest_hex,
        signature_hex: signature.signature_hex,
        signature_v: signature.v,
    })
}

fn submit_signed(
    chain_gateway: &dyn ChainGateway,
    identity: &IdentityTuple,
    action: SyncAction,
    payload: &SignedVersionPayload,
) -> Result<crate::chain::contract_client::ChainTxReceipt, AppError> {
    match action {
        SyncAction::AttestFirst => chain_gateway.submit_attest_first(identity, payload),
        SyncAction::Update => chain_gateway.submit_version_update(identity, payload),
    }
}

fn validate_attested_at_unix(
    payload: &VersionPayload,
    latest_onchain: Option<&VersionPayload>,
) -> Result<(), AppError> {
    if let Some(previous_payload) = latest_onchain {
        if payload.attested_at_unix <= previous_payload.attested_at_unix {
            warn!(
                "run outcome=warning-exit reason=non_increasing_attested_at_unix attested_at_unix={} previous_onchain_timestamp={}",
                payload.attested_at_unix, previous_payload.attested_at_unix
            );
            return Err(AppError::NonIncreasingAttestationTimestamp {
                attested_at_unix: payload.attested_at_unix,
                previous_onchain_timestamp: previous_payload.attested_at_unix,
            });
        }
    }
    Ok(())
}

fn action_for_chain_state(chain_state: &ChainTupleState) -> SyncAction {
    if chain_state.is_attested {
        SyncAction::Update
    } else {
        SyncAction::AttestFirst
    }
}

fn action_name(action: SyncAction) -> &'static str {
    match action {
        SyncAction::AttestFirst => "attestFirst",
        SyncAction::Update => "attestUpdate",
    }
}

fn log_chain_state(label: &str, chain_state: &ChainTupleState) {
    if let Some(latest) = chain_state.latest.as_ref() {
        info!(
            "chain state [{}]: is_attested={}, next_nonce={}, latest_tag={}, latest_commit={}, latest_attested_at_unix={}",
            label,
            chain_state.is_attested,
            chain_state.next_nonce,
            latest.monad_rpc_tag,
            latest.monad_rpc_commit,
            latest.attested_at_unix
        );
    } else {
        info!(
            "chain state [{}]: is_attested={}, next_nonce={}, latest=none",
            label, chain_state.is_attested, chain_state.next_nonce
        );
    }
}

fn now_unix() -> Result<u64, AppError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::ChainGateway(error.to_string()))?;
    Ok(now.as_secs())
}

fn normalize_hex(value: &str) -> String {
    value.trim().trim_start_matches("0x").to_ascii_lowercase()
}

fn freeze_entry_from_policy(
    policy: &UpdatePolicy,
    policy_decision: &PolicyDecision,
    ttl_cap_hours: u64,
    identity: &IdentityTuple,
    payload_signer: &dyn PayloadSigner,
) -> Result<ReleaseQueueEntry, AppError> {
    let payload = ReleasePayload {
        detected_at: policy.updated_at,
        release_tag: policy.release_tag.clone(),
        release_hash: policy.release_hash.clone(),
    };
    let payload_hash = hash_release_payload(&payload)?;
    let signature_bundle = payload_signer.sign_digest_for_identity(identity, &payload_hash)?;

    Ok(ReleaseQueueEntry {
        payload,
        payload_hash,
        signature: ReleaseSignature {
            signature_hex: signature_bundle.signature_hex,
            signature_v: signature_bundle.v,
        },
        metadata: ReleaseMetadata {
            updated_at: policy.updated_at,
            color_code: policy.color_code.clone(),
            policy_mode: policy.policy_mode.clone(),
            requested_ttl_hours: policy.ttl_hours,
            effective_ttl_hours: policy_decision.effective_ttl_hours,
            release_at_unix: policy_decision.release_at_unix,
            ttl_cap_hours: ttl_cap_hours.max(1),
        },
        status: ReleaseQueueStatus::Queued,
    })
}
