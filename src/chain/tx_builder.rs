use crate::chain::contract_client::IdentityTuple;
use crate::chain::signer::{SignatureBundle, Signer};
use crate::errors::AppError;
use crate::version::monad_rpc_version::MonadRpcVersion;
use serde::{Deserialize, Serialize};
use sha3::{Digest, Keccak256};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VersionPayload {
    pub attested_at_unix: u64,
    pub monad_rpc_tag: String,
    pub monad_rpc_commit: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignedVersionPayload {
    pub payload: VersionPayload,
    pub nonce: u64,
    pub deadline_unix: u64,
    pub digest_hex: String,
    pub signature_hex: String,
    pub signature_v: u8,
}

pub fn build_version_payload(
    version: &MonadRpcVersion,
    attested_at_unix: u64,
) -> Result<VersionPayload, AppError> {
    if version.monad_rpc_tag.trim().is_empty() {
        return Err(AppError::ChainGateway(
            "cannot build payload with empty monad_rpc_tag".to_string(),
        ));
    }
    if version.monad_rpc_commit.trim().is_empty() {
        return Err(AppError::ChainGateway(
            "cannot build payload with empty monad_rpc_commit".to_string(),
        ));
    }

    Ok(VersionPayload {
        attested_at_unix,
        monad_rpc_tag: version.monad_rpc_tag.clone(),
        monad_rpc_commit: version.monad_rpc_commit.clone(),
    })
}

pub fn build_attestation_digest_hex(
    identity: &IdentityTuple,
    payload: &VersionPayload,
    contract_address: &str,
    chain_id: u64,
    nonce: u64,
    deadline_unix: u64,
) -> Result<String, AppError> {
    let encoded = abi_encode_digest_fields(
        identity,
        payload,
        contract_address,
        chain_id,
        nonce,
        deadline_unix,
    )?;
    let digest = Keccak256::digest(encoded);
    Ok(format!("0x{}", hex::encode(digest)))
}

pub fn build_signed_payload(
    identity: &IdentityTuple,
    payload: VersionPayload,
    contract_address: &str,
    chain_id: u64,
    nonce: u64,
    deadline_unix: u64,
    signer: &Signer,
) -> Result<SignedVersionPayload, AppError> {
    let digest_hex = build_attestation_digest_hex(
        identity,
        &payload,
        contract_address,
        chain_id,
        nonce,
        deadline_unix,
    )?;
    let signature: SignatureBundle = signer.sign_digest(&digest_hex)?;

    Ok(SignedVersionPayload {
        payload,
        nonce,
        deadline_unix,
        digest_hex: signature.digest_hex,
        signature_hex: signature.signature_hex,
        signature_v: signature.v,
    })
}

fn abi_encode_digest_fields(
    identity: &IdentityTuple,
    payload: &VersionPayload,
    contract_address: &str,
    chain_id: u64,
    nonce: u64,
    deadline_unix: u64,
) -> Result<Vec<u8>, AppError> {
    let mut encoded = Vec::with_capacity(32 * 8);

    // uint256 attestedAtUnix
    encoded.extend(encode_u64_word(payload.attested_at_unix));
    // uint256 validatorId
    encoded.extend(encode_u64_word(identity.validator_id));
    // address contractAddress
    encoded.extend(encode_address_word(contract_address)?);
    // uint256 chainId
    encoded.extend(encode_u64_word(chain_id));
    // uint256 nonce
    encoded.extend(encode_u64_word(nonce));
    // uint256 deadline
    encoded.extend(encode_u64_word(deadline_unix));
    // bytes32 tagHash
    encoded.extend(Keccak256::digest(payload.monad_rpc_tag.as_bytes()));
    // bytes32 commitHash
    encoded.extend(Keccak256::digest(payload.monad_rpc_commit.as_bytes()));

    Ok(encoded)
}

fn encode_u64_word(value: u64) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[24..].copy_from_slice(&value.to_be_bytes());
    word
}

fn encode_address_word(raw_address: &str) -> Result<[u8; 32], AppError> {
    let address = raw_address.trim().trim_start_matches("0x");
    if address.len() != 40 {
        return Err(AppError::ChainGateway(format!(
            "invalid contract address length {}, expected 40 hex chars",
            address.len()
        )));
    }

    let decoded = hex::decode(address)?;
    let mut word = [0u8; 32];
    word[12..].copy_from_slice(&decoded);
    Ok(word)
}

#[cfg(test)]
mod tests {
    use super::{VersionPayload, build_attestation_digest_hex};
    use crate::chain::contract_client::IdentityTuple;

    #[test]
    fn digest_builder_is_deterministic() {
        let identity = IdentityTuple {
            validator_id: 73,
            validator_secp_pubkey:
                "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242".to_string(),
        };
        let payload = VersionPayload {
            attested_at_unix: 1_736_000_000,
            monad_rpc_tag: "v0.13.0".to_string(),
            monad_rpc_commit: "0a9cbb8227207a7b33ddf5caf7bd796e855df99f".to_string(),
        };

        let first = build_attestation_digest_hex(
            &identity,
            &payload,
            "0x1111111111111111111111111111111111111111",
            10143,
            7,
            1_736_000_300,
        )
        .expect("digest should build");

        let second = build_attestation_digest_hex(
            &identity,
            &payload,
            "0x1111111111111111111111111111111111111111",
            10143,
            7,
            1_736_000_300,
        )
        .expect("digest should build");

        assert_eq!(first, second);
        assert_eq!(first.len(), 66);
        assert!(first.starts_with("0x"));
    }

    #[test]
    fn digest_builder_changes_when_deadline_changes() {
        let identity = IdentityTuple {
            validator_id: 73,
            validator_secp_pubkey:
                "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242".to_string(),
        };
        let payload = VersionPayload {
            attested_at_unix: 1_736_000_000,
            monad_rpc_tag: "v0.13.0".to_string(),
            monad_rpc_commit: "0a9cbb8227207a7b33ddf5caf7bd796e855df99f".to_string(),
        };

        let first = build_attestation_digest_hex(
            &identity,
            &payload,
            "0x1111111111111111111111111111111111111111",
            10143,
            7,
            1_736_000_300,
        )
        .expect("digest should build");

        let second = build_attestation_digest_hex(
            &identity,
            &payload,
            "0x1111111111111111111111111111111111111111",
            10143,
            7,
            1_736_000_301,
        )
        .expect("digest should build");

        assert_ne!(first, second);
    }

    #[test]
    fn digest_builder_matches_known_vector() {
        let identity = IdentityTuple {
            validator_id: 73,
            validator_secp_pubkey:
                "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242".to_string(),
        };
        let payload = VersionPayload {
            attested_at_unix: 1_736_000_000,
            monad_rpc_tag: "v0.13.0".to_string(),
            monad_rpc_commit: "0a9cbb8227207a7b33ddf5caf7bd796e855df99f".to_string(),
        };

        let digest = build_attestation_digest_hex(
            &identity,
            &payload,
            "0x1111111111111111111111111111111111111111",
            10143,
            7,
            1_736_000_300,
        )
        .expect("digest should build");

        assert_eq!(
            digest,
            "0x5a667235d412e87335a83948da03284d9498185e6ea65b52da717a599609af0e"
        );
    }
}
