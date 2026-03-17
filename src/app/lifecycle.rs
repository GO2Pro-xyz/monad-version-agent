use crate::chain::contract_client::{
    ChainGateway, EthereumContractGateway, IdentityTuple, MockChainGateway,
};
use crate::chain::signer::{SignatureBundle, Signer};
use crate::chain::tx_builder::{
    SignedVersionPayload, VersionPayload, build_attestation_digest_hex, build_version_payload,
};
use crate::config::env::{AgentConfig, ChainGatewayMode};
use crate::errors::AppError;
use crate::keystore::recover::KeystoreRecoverer;
use crate::staking::precompile_client::StakingPrecompileClient;
use crate::staking::validator_lookup::ValidatorLookupService;
use crate::state::file_store::StateStore;
use crate::state::schema::AgentState;
use crate::version::monad_rpc_version::{MonadRpcVersion, MonadRpcVersionReader};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

pub trait VersionProvider {
    fn read_version(&self) -> Result<MonadRpcVersion, AppError>;
}

impl VersionProvider for MonadRpcVersionReader {
    fn read_version(&self) -> Result<MonadRpcVersion, AppError> {
        self.read()
    }
}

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
        "starting validator version agent one-shot reconciliation (rpc={})",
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
    info!("technical state path: {}", config.state_path.display());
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

    let state_store = StateStore::new(config.state_path.clone());
    let mut state = state_store.load_or_default()?;

    let version_reader = MonadRpcVersionReader::new(config.monad_rpc_binary.clone());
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

    startup_reconcile_once(
        &mut state,
        &state_store,
        &version_reader,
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

pub fn startup_reconcile_once(
    state: &mut AgentState,
    state_store: &StateStore,
    version_provider: &dyn VersionProvider,
    identity_provider: &dyn IdentityProvider,
    payload_signer: &dyn PayloadSigner,
    chain_gateway: &dyn ChainGateway,
    contract_address: &str,
    chain_id: u64,
    attestation_deadline_window_secs: u64,
) -> Result<(), AppError> {
    info!("running cold-start reconciliation");
    let current_version = version_provider.read_version()?;
    info!(
        "read local monad-rpc version: tag={}, commit={}",
        current_version.monad_rpc_tag, current_version.monad_rpc_commit
    );
    sync_current_version(
        state,
        state_store,
        &current_version,
        identity_provider,
        payload_signer,
        chain_gateway,
        contract_address,
        chain_id,
        attestation_deadline_window_secs,
    )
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

fn sync_current_version(
    state: &mut AgentState,
    state_store: &StateStore,
    current_version: &MonadRpcVersion,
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
    let initial_chain_state = fetch_chain_tuple_state(chain_gateway, &identity)?;
    log_chain_state("initial", &initial_chain_state);

    if let Some(onchain_latest) = initial_chain_state.latest.as_ref() {
        if version_matches_payload(current_version, onchain_latest) {
            info!(
                "no transaction required: on-chain version already matches local version (tag={}, commit={})",
                onchain_latest.monad_rpc_tag, onchain_latest.monad_rpc_commit
            );
            apply_state_sync(state, onchain_latest, None, None)?;
            state_store.save_atomic(state)?;
            info!("run outcome=noop state_reconciled=true");
            return Ok(());
        }
    }

    let desired_payload =
        desired_payload_for_version(state, current_version, initial_chain_state.latest.as_ref())?;
    info!(
        "prepared desired payload: attested_at_unix={}, tag={}, commit={}",
        desired_payload.attested_at_unix,
        desired_payload.monad_rpc_tag,
        desired_payload.monad_rpc_commit
    );
    persist_pending_payload(state, &desired_payload);
    state_store.save_atomic(state)?;
    info!("persisted pending payload to state store before submit");

    let outcome = submit_with_safe_retry(
        payload_signer,
        chain_gateway,
        &identity,
        current_version,
        desired_payload,
        initial_chain_state,
        contract_address,
        chain_id,
        attestation_deadline_window_secs,
    )?;

    match outcome {
        SyncSubmitOutcome::Submitted {
            payload,
            tx_hash,
            action,
        } => {
            info!(
                "run outcome=submitted action={} tx_hash={} tag={} commit={}",
                action_name(action),
                tx_hash,
                payload.monad_rpc_tag,
                payload.monad_rpc_commit
            );
            match action {
                SyncAction::AttestFirst => apply_state_sync(state, &payload, Some(tx_hash), None)?,
                SyncAction::Update => apply_state_sync(state, &payload, None, Some(tx_hash))?,
            }
        }
        SyncSubmitOutcome::Reconciled { payload } => {
            info!(
                "run outcome=reconciled on-chain version already present after retry path (tag={}, commit={})",
                payload.monad_rpc_tag, payload.monad_rpc_commit
            );
            apply_state_sync(state, &payload, None, None)?;
        }
    }

    state_store.save_atomic(state)?;
    Ok(())
}

fn submit_with_safe_retry(
    payload_signer: &dyn PayloadSigner,
    chain_gateway: &dyn ChainGateway,
    identity: &IdentityTuple,
    current_version: &MonadRpcVersion,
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
            return Ok(SyncSubmitOutcome::Submitted {
                payload: desired_payload,
                tx_hash: receipt.tx_hash,
                action: initial_action,
            });
        }
        Err(first_error) => {
            warn!(
                "submission failed for validator_id={}, reconciling chain state before retry: {}",
                identity.validator_id, first_error
            );
            let refreshed_chain_state = fetch_chain_tuple_state(chain_gateway, identity)?;
            log_chain_state("refreshed-after-first-failure", &refreshed_chain_state);
            if let Some(onchain_latest) = refreshed_chain_state.latest.as_ref() {
                if version_matches_payload(current_version, onchain_latest) {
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
                        if version_matches_payload(current_version, onchain_latest) {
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

fn desired_payload_for_version(
    state: &AgentState,
    current_version: &MonadRpcVersion,
    latest_onchain: Option<&VersionPayload>,
) -> Result<VersionPayload, AppError> {
    if let Some(payload) = pending_payload(state) {
        if version_matches_payload(current_version, &payload) {
            info!(
                "reusing pending payload from local state: attested_at_unix={}, tag={}, commit={}",
                payload.attested_at_unix, payload.monad_rpc_tag, payload.monad_rpc_commit
            );
            validate_attested_at_unix(&payload, latest_onchain)?;
            return Ok(payload);
        }
    }

    let payload = build_version_payload(current_version, now_unix()?)?;
    info!(
        "built new payload from current version observation: attested_at_unix={}, tag={}, commit={}",
        payload.attested_at_unix, payload.monad_rpc_tag, payload.monad_rpc_commit
    );
    validate_attested_at_unix(&payload, latest_onchain)?;
    Ok(payload)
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

fn apply_state_sync(
    state: &mut AgentState,
    payload: &VersionPayload,
    attest_tx_hash: Option<String>,
    update_tx_hash: Option<String>,
) -> Result<(), AppError> {
    state.last_observed_monad_rpc_tag = Some(payload.monad_rpc_tag.clone());
    state.last_observed_monad_rpc_commit = Some(payload.monad_rpc_commit.clone());
    state.last_onchain_monad_rpc_tag = Some(payload.monad_rpc_tag.clone());
    state.last_onchain_monad_rpc_commit = Some(payload.monad_rpc_commit.clone());
    if let Some(hash) = attest_tx_hash {
        state.last_attest_tx_hash = Some(hash);
    }
    if let Some(hash) = update_tx_hash {
        state.last_update_tx_hash = Some(hash);
    }
    state.last_successful_sync_unix = Some(now_unix()?);
    clear_pending_payload(state);
    Ok(())
}

fn persist_pending_payload(state: &mut AgentState, payload: &VersionPayload) {
    state.pending_monad_rpc_tag = Some(payload.monad_rpc_tag.clone());
    state.pending_monad_rpc_commit = Some(payload.monad_rpc_commit.clone());
    state.pending_attested_at_unix = Some(payload.attested_at_unix);
}

fn clear_pending_payload(state: &mut AgentState) {
    state.pending_monad_rpc_tag = None;
    state.pending_monad_rpc_commit = None;
    state.pending_attested_at_unix = None;
}

fn pending_payload(state: &AgentState) -> Option<VersionPayload> {
    Some(VersionPayload {
        attested_at_unix: state.pending_attested_at_unix?,
        monad_rpc_tag: state.pending_monad_rpc_tag.clone()?,
        monad_rpc_commit: state.pending_monad_rpc_commit.clone()?,
    })
}

fn version_matches_payload(current_version: &MonadRpcVersion, payload: &VersionPayload) -> bool {
    current_version.monad_rpc_tag == payload.monad_rpc_tag
        && current_version.monad_rpc_commit == payload.monad_rpc_commit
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
