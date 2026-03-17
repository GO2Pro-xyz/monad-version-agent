use crate::chain::tx_builder::{SignedVersionPayload, VersionPayload};
use crate::config::env::RegistryMethodConfig;
use crate::errors::AppError;
use ethers::abi::Abi;
use ethers::contract::Contract;
use ethers::core::types::{Address, Bytes, U64, U256};
use ethers::middleware::SignerMiddleware;
use ethers::providers::{Http, Provider};
use ethers::signers::{LocalWallet, Signer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::runtime::Runtime;
use tokio::time::{Duration, timeout};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IdentityTuple {
    pub validator_id: u64,
    pub validator_secp_pubkey: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChainTxReceipt {
    pub tx_hash: String,
    pub confirmed_at_unix: u64,
}

pub trait ChainGateway {
    fn get_next_nonce(&self, identity: &IdentityTuple) -> Result<u64, AppError>;
    fn is_attest_first_done(&self, identity: &IdentityTuple) -> Result<bool, AppError>;
    fn get_latest_version(
        &self,
        identity: &IdentityTuple,
    ) -> Result<Option<VersionPayload>, AppError>;
    fn submit_attest_first(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError>;
    fn submit_version_update(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError>;
}

type EthersClient = SignerMiddleware<Provider<Http>, LocalWallet>;

pub struct EthereumContractGateway {
    runtime: Runtime,
    contract: Contract<EthersClient>,
    methods: RegistryMethodConfig,
    confirmation_timeout_secs: u64,
}

impl EthereumContractGateway {
    pub fn new(
        rpc_url: &str,
        contract_address: &str,
        tx_sender_private_key: &str,
        chain_id: u64,
        abi_path: &Path,
        methods: RegistryMethodConfig,
        confirmation_timeout_secs: u64,
    ) -> Result<Self, AppError> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| {
                AppError::ChainGateway(format!("failed to build tokio runtime: {error}"))
            })?;

        let provider = Provider::<Http>::try_from(rpc_url).map_err(|error| {
            AppError::ChainGateway(format!("invalid rpc url `{rpc_url}`: {error}"))
        })?;

        let wallet = LocalWallet::from_str(tx_sender_private_key)
            .map_err(|error| {
                AppError::ChainGateway(format!("invalid tx sender private key: {error}"))
            })?
            .with_chain_id(chain_id);

        let client: Arc<EthersClient> = Arc::new(SignerMiddleware::new(provider, wallet));

        let address = Address::from_str(contract_address).map_err(|error| {
            AppError::ChainGateway(format!(
                "invalid registry contract address `{contract_address}`: {error}"
            ))
        })?;

        let abi = load_registry_abi(abi_path)?;
        let contract = Contract::new(address, abi, client);

        Ok(Self {
            runtime,
            contract,
            methods,
            confirmation_timeout_secs,
        })
    }
}

impl ChainGateway for EthereumContractGateway {
    fn get_next_nonce(&self, identity: &IdentityTuple) -> Result<u64, AppError> {
        let secp_bytes =
            decode_hex_bytes("validator_secp_pubkey", &identity.validator_secp_pubkey)?;

        self.runtime.block_on(async {
            let call = self
                .contract
                .method::<_, U256>(
                    &self.methods.next_nonce,
                    (identity.validator_id, secp_bytes),
                )
                .map_err(|error| map_chain_error("build get_next_nonce call", error))?;
            let nonce = call
                .call()
                .await
                .map_err(|error| map_chain_error("call get_next_nonce", error))?;
            u256_to_u64(nonce, "next_nonce")
        })
    }

    fn is_attest_first_done(&self, identity: &IdentityTuple) -> Result<bool, AppError> {
        let secp_bytes =
            decode_hex_bytes("validator_secp_pubkey", &identity.validator_secp_pubkey)?;

        self.runtime.block_on(async {
            let call = self
                .contract
                .method::<_, bool>(
                    &self.methods.is_attested,
                    (identity.validator_id, secp_bytes),
                )
                .map_err(|error| map_chain_error("build is_attested call", error))?;
            call.call()
                .await
                .map_err(|error| map_chain_error("call is_attested", error))
        })
    }

    fn get_latest_version(
        &self,
        identity: &IdentityTuple,
    ) -> Result<Option<VersionPayload>, AppError> {
        let secp_bytes =
            decode_hex_bytes("validator_secp_pubkey", &identity.validator_secp_pubkey)?;

        self.runtime.block_on(async {
            let call = self
                .contract
                .method::<_, (U256, String, String)>(
                    &self.methods.latest_version,
                    (identity.validator_id, secp_bytes),
                )
                .map_err(|error| map_chain_error("build get_latest_version call", error))?;
            let (timestamp, tag, commit) = call
                .call()
                .await
                .map_err(|error| map_chain_error("call get_latest_version", error))?;

            Ok(Some(VersionPayload {
                attested_at_unix: u256_to_u64(timestamp, "latest_version.timestamp")?,
                monad_rpc_tag: tag,
                monad_rpc_commit: commit,
            }))
        })
    }

    fn submit_attest_first(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError> {
        let secp_bytes =
            decode_hex_bytes("validator_secp_pubkey", &identity.validator_secp_pubkey)?;
        let signature = decode_hex_bytes("signature_hex", &payload.signature_hex)?;

        self.runtime.block_on(async {
            let method = self
                .contract
                .method::<_, ()>(
                    &self.methods.attest_first,
                    (
                        identity.validator_id,
                        secp_bytes,
                        payload.payload.attested_at_unix,
                        payload.payload.monad_rpc_tag.clone(),
                        payload.payload.monad_rpc_commit.clone(),
                        payload.nonce,
                        payload.deadline_unix,
                        signature,
                    ),
                )
                .map_err(|error| map_chain_error("build attestFirst tx", error))?;

            let pending = method
                .send()
                .await
                .map_err(|error| map_chain_error("send attestFirst tx", error))?;
            let tx_hash = format!("{:#x}", pending.tx_hash());

            let receipt = timeout(Duration::from_secs(self.confirmation_timeout_secs), pending)
                .await
                .map_err(|_| {
                    AppError::ChainGateway(format!(
                        "attestFirst confirmation timeout after {} seconds",
                        self.confirmation_timeout_secs
                    ))
                })?
                .map_err(|error| map_chain_error("await attestFirst receipt", error))?
                .ok_or_else(|| {
                    AppError::ChainGateway("attestFirst tx dropped without receipt".to_string())
                })?;

            ensure_success_status(&receipt.status, "attestFirst")?;

            Ok(ChainTxReceipt {
                tx_hash,
                confirmed_at_unix: now_unix()?,
            })
        })
    }

    fn submit_version_update(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError> {
        let secp_bytes =
            decode_hex_bytes("validator_secp_pubkey", &identity.validator_secp_pubkey)?;
        let signature = decode_hex_bytes("signature_hex", &payload.signature_hex)?;

        self.runtime.block_on(async {
            let method = self
                .contract
                .method::<_, ()>(
                    &self.methods.attest_update,
                    (
                        identity.validator_id,
                        secp_bytes,
                        payload.payload.attested_at_unix,
                        payload.payload.monad_rpc_tag.clone(),
                        payload.payload.monad_rpc_commit.clone(),
                        payload.nonce,
                        payload.deadline_unix,
                        signature,
                    ),
                )
                .map_err(|error| map_chain_error("build attestUpdate tx", error))?;

            let pending = method
                .send()
                .await
                .map_err(|error| map_chain_error("send attestUpdate tx", error))?;
            let tx_hash = format!("{:#x}", pending.tx_hash());

            let receipt = timeout(Duration::from_secs(self.confirmation_timeout_secs), pending)
                .await
                .map_err(|_| {
                    AppError::ChainGateway(format!(
                        "attestUpdate confirmation timeout after {} seconds",
                        self.confirmation_timeout_secs
                    ))
                })?
                .map_err(|error| map_chain_error("await attestUpdate receipt", error))?
                .ok_or_else(|| {
                    AppError::ChainGateway("attestUpdate tx dropped without receipt".to_string())
                })?;

            ensure_success_status(&receipt.status, "attestUpdate")?;

            Ok(ChainTxReceipt {
                tx_hash,
                confirmed_at_unix: now_unix()?,
            })
        })
    }
}

#[derive(Debug, Clone)]
pub struct MockChainGateway {
    state_path: PathBuf,
}

impl MockChainGateway {
    pub fn new(state_path: PathBuf) -> Self {
        Self { state_path }
    }

    fn load_state(&self) -> Result<MockChainState, AppError> {
        if !self.state_path.exists() {
            return Ok(MockChainState::default());
        }
        let content = fs::read_to_string(&self.state_path)?;
        Ok(serde_json::from_str(&content)?)
    }

    fn save_state_atomic(&self, state: &MockChainState) -> Result<(), AppError> {
        if let Some(parent_dir) = self.state_path.parent() {
            fs::create_dir_all(parent_dir)?;
        }
        let temp_path = self.state_path.with_extension("json.tmp");
        let file = File::create(&temp_path)?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, state)?;
        writer.flush()?;
        drop(writer);
        fs::rename(temp_path, &self.state_path)?;
        Ok(())
    }

    fn tuple_key(identity: &IdentityTuple) -> String {
        format!(
            "{}:{}",
            identity.validator_id,
            identity.validator_secp_pubkey.to_ascii_lowercase()
        )
    }

    fn next_receipt(
        action: &str,
        key: &str,
        payload: &SignedVersionPayload,
        sequence: u64,
    ) -> Result<ChainTxReceipt, AppError> {
        let input = format!(
            "{action}:{key}:{sequence}:{}:{}:{}:{}:{}:{}",
            payload.payload.attested_at_unix,
            payload.payload.monad_rpc_tag,
            payload.payload.monad_rpc_commit,
            payload.nonce,
            payload.deadline_unix,
            payload.digest_hex
        );
        let digest = Sha256::digest(input.as_bytes());
        let tx_hash = format!("0x{}", hex::encode(digest));
        Ok(ChainTxReceipt {
            tx_hash,
            confirmed_at_unix: now_unix()?,
        })
    }
}

impl ChainGateway for MockChainGateway {
    fn get_next_nonce(&self, identity: &IdentityTuple) -> Result<u64, AppError> {
        let state = self.load_state()?;
        let key = Self::tuple_key(identity);
        let next = state.next_nonces.get(&key).copied().unwrap_or(0);
        Ok(next)
    }

    fn is_attest_first_done(&self, identity: &IdentityTuple) -> Result<bool, AppError> {
        let state = self.load_state()?;
        let key = Self::tuple_key(identity);
        Ok(state.records.contains_key(&key))
    }

    fn get_latest_version(
        &self,
        identity: &IdentityTuple,
    ) -> Result<Option<VersionPayload>, AppError> {
        let state = self.load_state()?;
        let key = Self::tuple_key(identity);
        Ok(state.records.get(&key).cloned())
    }

    fn submit_attest_first(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError> {
        let key = Self::tuple_key(identity);
        let mut state = self.load_state()?;

        if state.records.contains_key(&key) {
            return Err(AppError::ChainGateway(
                "attestFirst already exists for tuple".to_string(),
            ));
        }
        let expected_nonce = state.next_nonces.get(&key).copied().unwrap_or(0);
        if payload.nonce != expected_nonce {
            return Err(AppError::ChainGateway(format!(
                "invalid nonce for attestFirst: got {}, expected {}",
                payload.nonce, expected_nonce
            )));
        }
        let current_time = now_unix()?;
        if current_time > payload.deadline_unix {
            return Err(AppError::ChainGateway(format!(
                "attestFirst deadline expired: current={}, deadline={}",
                current_time, payload.deadline_unix
            )));
        }

        state.sequence += 1;
        state.records.insert(key.clone(), payload.payload.clone());
        state.next_nonces.insert(key.clone(), expected_nonce + 1);
        self.save_state_atomic(&state)?;

        Self::next_receipt("attest-first", &key, payload, state.sequence)
    }

    fn submit_version_update(
        &self,
        identity: &IdentityTuple,
        payload: &SignedVersionPayload,
    ) -> Result<ChainTxReceipt, AppError> {
        let key = Self::tuple_key(identity);
        let mut state = self.load_state()?;

        if !state.records.contains_key(&key) {
            return Err(AppError::ChainGateway(
                "cannot update before attestFirst".to_string(),
            ));
        }
        let expected_nonce = state.next_nonces.get(&key).copied().unwrap_or(0);
        if payload.nonce != expected_nonce {
            return Err(AppError::ChainGateway(format!(
                "invalid nonce for update: got {}, expected {}",
                payload.nonce, expected_nonce
            )));
        }
        let current_time = now_unix()?;
        if current_time > payload.deadline_unix {
            return Err(AppError::ChainGateway(format!(
                "update deadline expired: current={}, deadline={}",
                current_time, payload.deadline_unix
            )));
        }
        let previous = state
            .records
            .get(&key)
            .ok_or_else(|| AppError::ChainGateway("missing prior record".to_string()))?;
        if payload.payload.attested_at_unix <= previous.attested_at_unix {
            return Err(AppError::ChainGateway(format!(
                "update timestamp must increase: got {}, previous {}",
                payload.payload.attested_at_unix, previous.attested_at_unix
            )));
        }

        state.sequence += 1;
        state.records.insert(key.clone(), payload.payload.clone());
        state.next_nonces.insert(key.clone(), expected_nonce + 1);
        self.save_state_atomic(&state)?;

        Self::next_receipt("update", &key, payload, state.sequence)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct MockChainState {
    schema_version: u32,
    sequence: u64,
    records: BTreeMap<String, VersionPayload>,
    #[serde(default)]
    next_nonces: BTreeMap<String, u64>,
}

impl Default for MockChainState {
    fn default() -> Self {
        Self {
            schema_version: 1,
            sequence: 0,
            records: BTreeMap::new(),
            next_nonces: BTreeMap::new(),
        }
    }
}

fn load_registry_abi(path: &Path) -> Result<Abi, AppError> {
    let content = fs::read_to_string(path).map_err(|error| {
        AppError::ChainGateway(format!(
            "failed to read registry ABI file `{}`: {}",
            path.display(),
            error
        ))
    })?;

    let value: serde_json::Value = serde_json::from_str(&content)?;
    if let Some(abi_value) = value.get("abi") {
        serde_json::from_value(abi_value.clone()).map_err(|error| {
            AppError::ChainGateway(format!("invalid `abi` field in registry ABI file: {error}"))
        })
    } else {
        serde_json::from_value(value)
            .map_err(|error| AppError::ChainGateway(format!("invalid ABI json: {error}")))
    }
}

fn decode_hex_bytes(field: &str, raw_hex: &str) -> Result<Bytes, AppError> {
    let normalized = raw_hex.trim().trim_start_matches("0x");
    if normalized.is_empty() {
        return Err(AppError::ChainGateway(format!(
            "field `{field}` is empty, expected hex value"
        )));
    }
    if normalized.len() % 2 != 0 {
        return Err(AppError::ChainGateway(format!(
            "field `{field}` has odd hex length {}",
            normalized.len()
        )));
    }
    let decoded = hex::decode(normalized)
        .map_err(|error| AppError::ChainGateway(format!("invalid hex in `{field}`: {error}")))?;
    Ok(Bytes::from(decoded))
}

fn u256_to_u64(value: U256, field: &str) -> Result<u64, AppError> {
    if value > U256::from(u64::MAX) {
        return Err(AppError::ChainGateway(format!(
            "value overflow for `{field}`: {value}"
        )));
    }
    Ok(value.as_u64())
}

fn ensure_success_status(status: &Option<U64>, method: &str) -> Result<(), AppError> {
    if matches!(status, Some(value) if *value == U64::zero()) {
        return Err(AppError::ChainGateway(format!(
            "{method} transaction failed on-chain"
        )));
    }
    Ok(())
}

fn map_chain_error(context: &str, error: impl std::fmt::Display) -> AppError {
    AppError::ChainGateway(format!("{context}: {error}"))
}

fn now_unix() -> Result<u64, AppError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| AppError::ChainGateway(error.to_string()))?;
    Ok(now.as_secs())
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
