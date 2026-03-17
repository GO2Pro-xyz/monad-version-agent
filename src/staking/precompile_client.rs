use crate::errors::AppError;
use crate::resilience::{RetryPolicy, retry_blocking};
use reqwest::blocking::Client;
use serde::Deserialize;
use serde_json::json;
use std::time::Duration;

pub const STAKING_PRECOMPILE_ADDRESS: &str = "0x0000000000000000000000000000000000001000";

const GET_VALIDATOR_SELECTOR: &str = "2b6d639a";
const GET_CONSENSUS_VALSET_SELECTOR: &str = "fb29b729";
const STAKING_RPC_CONNECT_TIMEOUT_SECS: u64 = 2;
const STAKING_RPC_REQUEST_TIMEOUT_SECS: u64 = 8;

#[derive(Debug, Clone)]
pub struct ValidatorRecord {
    pub validator_id: u64,
    pub secp_pubkey: String,
}

#[derive(Debug, Clone)]
pub struct ConsensusValsetPage {
    pub is_done: bool,
    pub next_index: u64,
    pub validator_ids: Vec<u64>,
}

#[derive(Debug, Clone)]
pub struct StakingPrecompileClient {
    rpc_endpoint: String,
    precompile_address: String,
    http_client: Client,
}

impl StakingPrecompileClient {
    pub fn new(rpc_endpoint: String) -> Self {
        let http_client = Client::builder()
            .connect_timeout(Duration::from_secs(STAKING_RPC_CONNECT_TIMEOUT_SECS))
            .timeout(Duration::from_secs(STAKING_RPC_REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| Client::new());

        Self {
            rpc_endpoint,
            precompile_address: STAKING_PRECOMPILE_ADDRESS.to_string(),
            http_client,
        }
    }

    pub fn get_validator(&self, validator_id: u64) -> Result<ValidatorRecord, AppError> {
        let calldata = encode_u64_selector_call(GET_VALIDATOR_SELECTOR, validator_id);
        let raw_result = self.eth_call(&calldata)?;
        decode_get_validator_response(validator_id, &raw_result)
    }

    pub fn get_consensus_valset(&self, start_index: u64) -> Result<ConsensusValsetPage, AppError> {
        let calldata = encode_u64_selector_call(GET_CONSENSUS_VALSET_SELECTOR, start_index);
        let raw_result = self.eth_call(&calldata)?;
        decode_get_consensus_valset_response(&raw_result)
    }

    fn eth_call(&self, calldata: &str) -> Result<String, AppError> {
        retry_blocking(
            "staking eth_call",
            RetryPolicy::standard_external(),
            AppError::is_retriable,
            || self.eth_call_once(calldata),
        )
    }

    fn eth_call_once(&self, calldata: &str) -> Result<String, AppError> {
        let request_body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_call",
            "params": [
                {
                    "to": self.precompile_address,
                    "data": calldata,
                },
                "latest"
            ]
        });

        let response = self
            .http_client
            .post(&self.rpc_endpoint)
            .json(&request_body)
            .send()?
            .error_for_status()?;

        let rpc_response: RpcResponse = response.json()?;
        if let Some(error) = rpc_response.error {
            return Err(AppError::Rpc {
                code: error.code,
                message: error.message,
            });
        }

        rpc_response.result.ok_or_else(|| AppError::Rpc {
            code: -1,
            message: "eth_call returned no result".to_string(),
        })
    }
}

#[derive(Debug, Deserialize)]
struct RpcResponse {
    result: Option<String>,
    error: Option<RpcError>,
}

#[derive(Debug, Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

fn encode_u64_selector_call(selector: &str, value: u64) -> String {
    format!("0x{selector}{value:064x}")
}

fn decode_get_validator_response(
    validator_id: u64,
    raw_result: &str,
) -> Result<ValidatorRecord, AppError> {
    let bytes = decode_hex_payload(raw_result)?;

    // Tuple layout head words:
    // [0] authAddress
    // ...
    // [10] offset to secp bytes
    // [11] offset to bls bytes
    let secp_offset = read_word_u64(&bytes, 10)? as usize;
    let secp_pubkey = read_dynamic_bytes(&bytes, secp_offset)?;
    let normalized = format!("0x{}", hex::encode(secp_pubkey));

    Ok(ValidatorRecord {
        validator_id,
        secp_pubkey: normalized,
    })
}

fn decode_get_consensus_valset_response(raw_result: &str) -> Result<ConsensusValsetPage, AppError> {
    let bytes = decode_hex_payload(raw_result)?;

    // Tuple layout:
    // [0] bool is_done
    // [1] uint64 next_index
    // [2] offset to validator_ids array
    let is_done = read_word_bool(&bytes, 0)?;
    let next_index = read_word_u64(&bytes, 1)?;
    let array_offset = read_word_u64(&bytes, 2)? as usize;

    if array_offset + 32 > bytes.len() {
        return Err(AppError::AbiDecode(
            "validator_ids offset exceeds return payload".to_string(),
        ));
    }

    let len = read_word_u64_at_offset(&bytes, array_offset)? as usize;
    let mut validator_ids = Vec::with_capacity(len);
    for item_index in 0..len {
        let word_offset = array_offset + 32 + item_index * 32;
        let value = read_word_u64_at_offset(&bytes, word_offset)?;
        validator_ids.push(value);
    }

    Ok(ConsensusValsetPage {
        is_done,
        next_index,
        validator_ids,
    })
}

fn decode_hex_payload(raw: &str) -> Result<Vec<u8>, AppError> {
    let trimmed = raw.trim();
    if !trimmed.starts_with("0x") {
        return Err(AppError::AbiDecode(
            "eth_call result is not 0x-prefixed".to_string(),
        ));
    }
    let payload = &trimmed[2..];
    if payload.is_empty() {
        return Err(AppError::AbiDecode(
            "eth_call returned empty payload".to_string(),
        ));
    }
    if payload.len() % 2 != 0 {
        return Err(AppError::AbiDecode(
            "eth_call returned payload with odd hex length".to_string(),
        ));
    }

    Ok(hex::decode(payload)?)
}

fn read_word_u64(bytes: &[u8], word_index: usize) -> Result<u64, AppError> {
    read_word_u64_at_offset(bytes, word_index * 32)
}

fn read_word_u64_at_offset(bytes: &[u8], offset: usize) -> Result<u64, AppError> {
    if offset + 32 > bytes.len() {
        return Err(AppError::AbiDecode(format!(
            "word at offset {offset} is out of bounds"
        )));
    }
    let word = &bytes[offset..offset + 32];
    let mut output = [0u8; 8];
    output.copy_from_slice(&word[24..32]);
    Ok(u64::from_be_bytes(output))
}

fn read_word_bool(bytes: &[u8], word_index: usize) -> Result<bool, AppError> {
    let offset = word_index * 32;
    if offset + 32 > bytes.len() {
        return Err(AppError::AbiDecode(format!(
            "bool word at index {word_index} is out of bounds"
        )));
    }
    let word = &bytes[offset..offset + 32];
    match word[31] {
        0 => Ok(false),
        1 => {
            if word[..31].iter().all(|byte| *byte == 0) {
                Ok(true)
            } else {
                Err(AppError::AbiDecode(
                    "bool word has non-zero prefix bytes".to_string(),
                ))
            }
        }
        value => Err(AppError::AbiDecode(format!(
            "invalid bool value in ABI word: {value}"
        ))),
    }
}

fn read_dynamic_bytes(bytes: &[u8], offset: usize) -> Result<Vec<u8>, AppError> {
    let len = read_word_u64_at_offset(bytes, offset)? as usize;
    let data_offset = offset + 32;
    let data_end = data_offset
        .checked_add(len)
        .ok_or_else(|| AppError::AbiDecode("overflow while reading dynamic bytes".to_string()))?;
    if data_end > bytes.len() {
        return Err(AppError::AbiDecode(
            "dynamic bytes range exceeds payload".to_string(),
        ));
    }
    Ok(bytes[data_offset..data_end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::{decode_get_consensus_valset_response, decode_get_validator_response};

    #[test]
    fn decode_consensus_valset_page() {
        let mut words: Vec<[u8; 32]> = Vec::new();

        // is_done = false
        words.push([0u8; 32]);

        // next_index = 100
        let mut next_index = [0u8; 32];
        next_index[31] = 100;
        words.push(next_index);

        // offset = 0x60
        let mut offset = [0u8; 32];
        offset[31] = 0x60;
        words.push(offset);

        // dynamic array length = 3
        let mut len = [0u8; 32];
        len[31] = 3;
        words.push(len);

        // validator ids = [4, 1, 9]
        for id in [4u8, 1u8, 9u8] {
            let mut word = [0u8; 32];
            word[31] = id;
            words.push(word);
        }

        let hex = words
            .iter()
            .flat_map(|word| word.iter())
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let payload = format!("0x{hex}");

        let page = decode_get_consensus_valset_response(&payload).expect("expected decode success");
        assert!(!page.is_done);
        assert_eq!(page.next_index, 100);
        assert_eq!(page.validator_ids, vec![4, 1, 9]);
    }

    #[test]
    fn decode_validator_record_extracts_secp_pubkey() {
        // Prepare a payload with secp offset at 0x180 and a 33-byte compressed key.
        let mut bytes = vec![0u8; 0x180 + 32 + 64];
        let secp_key =
            hex::decode("025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242")
                .expect("valid secp key hex");

        // word 10 offset
        let offset = 0x180u64.to_be_bytes();
        bytes[(10 * 32 + 24)..(10 * 32 + 32)].copy_from_slice(&offset);

        // dynamic bytes length at 0x180
        let len = (secp_key.len() as u64).to_be_bytes();
        bytes[(0x180 + 24)..(0x180 + 32)].copy_from_slice(&len);

        // data
        let start = 0x180 + 32;
        let end = start + secp_key.len();
        bytes[start..end].copy_from_slice(&secp_key);

        let payload = format!("0x{}", hex::encode(bytes));
        let record = decode_get_validator_response(73, &payload).expect("decode should succeed");
        assert_eq!(record.validator_id, 73);
        assert_eq!(
            record.secp_pubkey,
            "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242"
        );
    }
}
