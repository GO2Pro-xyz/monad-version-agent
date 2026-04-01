use crate::chain::contract_client::IdentityTuple;
use crate::chain::signer::{ethereum_address_from_compressed_pubkey, recover_ethereum_address};
use crate::errors::AppError;
use crate::release::policy::{ColorCode, PolicyMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

pub const RELEASE_QUEUE_SCHEMA_VERSION: u32 = 1;
pub const PROBLEMATIC_RELEASE_QUEUE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseQueueState {
    pub schema_version: u32,
    #[serde(default)]
    pub entries: Vec<ReleaseQueueEntry>,
}

impl Default for ReleaseQueueState {
    fn default() -> Self {
        Self {
            schema_version: RELEASE_QUEUE_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseQueueEntry {
    pub payload: ReleasePayload,
    pub payload_hash: String,
    pub signature: ReleaseSignature,
    pub metadata: ReleaseMetadata,
    pub status: ReleaseQueueStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleasePayload {
    pub detected_at: u64,
    pub release_tag: String,
    pub release_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseSignature {
    pub signature_hex: String,
    pub signature_v: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseMetadata {
    pub updated_at: u64,
    pub color_code: ColorCode,
    pub policy_mode: PolicyMode,
    pub requested_ttl_hours: u64,
    pub effective_ttl_hours: u64,
    pub release_at_unix: u64,
    pub ttl_cap_hours: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseQueueStatus {
    Queued,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProblematicReleaseQueueEntry {
    pub secp_pub_key: String,
    pub payload: ReleasePayload,
    pub payload_hash: String,
    pub signature: ReleaseSignature,
    pub metadata: ReleaseMetadata,
    pub status: ReleaseQueueStatus,
    pub integrity_error: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProblematicReleaseQueueState {
    pub schema_version: u32,
    #[serde(default)]
    pub entries: Vec<ProblematicReleaseQueueEntry>,
}

impl Default for ProblematicReleaseQueueState {
    fn default() -> Self {
        Self {
            schema_version: PROBLEMATIC_RELEASE_QUEUE_SCHEMA_VERSION,
            entries: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReleaseQueueStore {
    path: PathBuf,
}

impl ReleaseQueueStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn problematic_entries_store(&self) -> ProblematicReleaseQueueStore {
        ProblematicReleaseQueueStore::new(derive_problematic_queue_path(&self.path))
    }

    pub fn load_or_default(&self) -> Result<ReleaseQueueState, AppError> {
        if !self.path.exists() {
            return Ok(ReleaseQueueState::default());
        }

        let content = fs::read_to_string(&self.path)?;
        let mut state: ReleaseQueueState = serde_json::from_str(&content)?;
        if state.schema_version != RELEASE_QUEUE_SCHEMA_VERSION {
            state.schema_version = RELEASE_QUEUE_SCHEMA_VERSION;
        }
        Ok(state)
    }

    pub fn save_atomic(&self, state: &ReleaseQueueState) -> Result<(), AppError> {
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

#[derive(Debug, Clone)]
pub struct ProblematicReleaseQueueStore {
    path: PathBuf,
}

impl ProblematicReleaseQueueStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn load_or_default(&self) -> Result<ProblematicReleaseQueueState, AppError> {
        if !self.path.exists() {
            return Ok(ProblematicReleaseQueueState::default());
        }

        let content = fs::read_to_string(&self.path)?;
        let mut state: ProblematicReleaseQueueState = serde_json::from_str(&content)?;
        if state.schema_version != PROBLEMATIC_RELEASE_QUEUE_SCHEMA_VERSION {
            state.schema_version = PROBLEMATIC_RELEASE_QUEUE_SCHEMA_VERSION;
        }
        Ok(state)
    }

    pub fn append(&self, entry: ProblematicReleaseQueueEntry) -> Result<(), AppError> {
        let mut state = self.load_or_default()?;
        state.entries.push(entry);
        self.save_atomic(&state)
    }

    pub fn save_atomic(&self, state: &ProblematicReleaseQueueState) -> Result<(), AppError> {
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

pub fn hash_release_payload(payload: &ReleasePayload) -> Result<String, AppError> {
    let canonical = canonical_payload(payload)?;
    let digest = Sha256::digest(canonical.as_bytes());
    Ok(format!("0x{}", hex::encode(digest)))
}

pub fn verify_release_queue_entry_integrity(
    entry: &ReleaseQueueEntry,
    expected_identity: &IdentityTuple,
) -> Result<(), AppError> {
    let computed_payload_hash = hash_release_payload(&entry.payload)?;
    if normalize_hex(&computed_payload_hash) != normalize_hex(&entry.payload_hash) {
        return Err(AppError::Integrity(format!(
            "payload hash mismatch for queue head: computed={}, stored={}",
            computed_payload_hash, entry.payload_hash
        )));
    }

    let recovered = recover_ethereum_address(&entry.payload_hash, &entry.signature.signature_hex)?;
    let expected =
        ethereum_address_from_compressed_pubkey(&expected_identity.validator_secp_pubkey)?;
    if normalize_hex(&recovered) != normalize_hex(&expected) {
        return Err(AppError::Integrity(format!(
            "signature signer mismatch for queue head: recovered={}, expected={}",
            recovered, expected
        )));
    }

    Ok(())
}

fn canonical_payload(payload: &ReleasePayload) -> Result<String, AppError> {
    serde_json::to_string(payload)
        .map_err(|error| AppError::Integrity(format!("failed to canonicalize payload: {error}")))
}

fn normalize_hex(value: &str) -> String {
    value.trim().trim_start_matches("0x").to_ascii_lowercase()
}

fn derive_problematic_queue_path(queue_path: &Path) -> PathBuf {
    let file_stem = queue_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("release-queue");
    let file_name = format!("{file_stem}-problematic.json");
    match queue_path.parent() {
        Some(parent_dir) => parent_dir.join(file_name),
        None => PathBuf::from(file_name),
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
