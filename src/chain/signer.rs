use crate::errors::AppError;
use secp256k1::ecdsa::{RecoverableSignature, RecoveryId};
use secp256k1::{Message, PublicKey, Secp256k1, SecretKey};
use sha3::{Digest, Keccak256};

#[derive(Debug, Clone)]
pub struct SignatureBundle {
    pub digest_hex: String,
    pub signature_hex: String,
    pub r_hex: String,
    pub s_hex: String,
    pub v: u8,
    pub recovery_id: u8,
}

#[derive(Debug, Clone)]
pub struct Signer {
    secret_key: SecretKey,
}

impl Signer {
    pub fn from_private_key_hex(raw_private_key: &str) -> Result<Self, AppError> {
        let private_key = normalize_private_key(raw_private_key)?;
        let secret_key = SecretKey::from_byte_array(private_key)
            .map_err(|error| AppError::Crypto(error.to_string()))?;
        Ok(Self { secret_key })
    }

    pub fn sign_digest(&self, raw_digest_hex: &str) -> Result<SignatureBundle, AppError> {
        let digest = normalize_digest(raw_digest_hex)?;
        let message = Message::from_digest(digest);

        let secp = Secp256k1::new();
        let recoverable_signature = secp.sign_ecdsa_recoverable(message, &self.secret_key);
        let (recovery_id, compact_bytes) = recoverable_signature.serialize_compact();

        let recovery_id_u8 = i32::from(recovery_id) as u8;
        let v = recovery_id_u8.checked_add(27).ok_or_else(|| {
            AppError::Crypto("failed to convert recovery id into ethereum v".to_string())
        })?;

        let r = &compact_bytes[0..32];
        let s = &compact_bytes[32..64];
        let signature_hex = format!("0x{}{}{:02x}", hex::encode(r), hex::encode(s), v);

        Ok(SignatureBundle {
            digest_hex: format!("0x{}", hex::encode(digest)),
            signature_hex,
            r_hex: format!("0x{}", hex::encode(r)),
            s_hex: format!("0x{}", hex::encode(s)),
            v,
            recovery_id: recovery_id_u8,
        })
    }

    pub fn ethereum_address(&self) -> String {
        let secp = Secp256k1::new();
        let pubkey = PublicKey::from_secret_key(&secp, &self.secret_key);
        public_key_to_eth_address(&pubkey)
    }
}

pub fn recover_ethereum_address(
    raw_digest_hex: &str,
    signature_hex: &str,
) -> Result<String, AppError> {
    let digest = normalize_digest(raw_digest_hex)?;
    let (signature, _) = decode_signature_hex(signature_hex)?;

    let message = Message::from_digest(digest);
    let secp = Secp256k1::new();
    let pubkey = secp
        .recover_ecdsa(message, &signature)
        .map_err(|error| AppError::Crypto(error.to_string()))?;

    Ok(public_key_to_eth_address(&pubkey))
}

pub fn ethereum_address_from_compressed_pubkey(raw_pubkey_hex: &str) -> Result<String, AppError> {
    let normalized = raw_pubkey_hex.trim().trim_start_matches("0x");
    if normalized.len() != 66 {
        return Err(AppError::Crypto(format!(
            "invalid compressed pubkey length {}, expected 66 hex chars",
            normalized.len()
        )));
    }

    let decoded = hex::decode(normalized)?;
    let pubkey =
        PublicKey::from_slice(&decoded).map_err(|error| AppError::Crypto(error.to_string()))?;
    Ok(public_key_to_eth_address(&pubkey))
}

fn normalize_private_key(raw_private_key: &str) -> Result<[u8; 32], AppError> {
    let key = raw_private_key.trim().trim_start_matches("0x");
    if key.len() != 64 {
        return Err(AppError::Crypto(format!(
            "invalid private key length {}, expected 64 hex chars",
            key.len()
        )));
    }
    let decoded = hex::decode(key)?;
    let array: [u8; 32] = decoded
        .as_slice()
        .try_into()
        .map_err(|_| AppError::Crypto("private key is not 32 bytes".to_string()))?;
    Ok(array)
}

fn normalize_digest(raw_digest_hex: &str) -> Result<[u8; 32], AppError> {
    let digest = raw_digest_hex.trim().trim_start_matches("0x");
    if digest.len() != 64 {
        return Err(AppError::Crypto(format!(
            "invalid digest length {}, expected 64 hex chars",
            digest.len()
        )));
    }
    let decoded = hex::decode(digest)?;
    let array: [u8; 32] = decoded
        .as_slice()
        .try_into()
        .map_err(|_| AppError::Crypto("digest is not 32 bytes".to_string()))?;
    Ok(array)
}

fn decode_signature_hex(signature_hex: &str) -> Result<(RecoverableSignature, u8), AppError> {
    let signature = signature_hex.trim().trim_start_matches("0x");
    if signature.len() != 130 {
        return Err(AppError::Crypto(format!(
            "invalid signature length {}, expected 130 hex chars",
            signature.len()
        )));
    }

    let decoded = hex::decode(signature)?;
    let mut compact = [0u8; 64];
    compact.copy_from_slice(&decoded[0..64]);

    let v = decoded[64];
    let recovery_id_u8 = match v {
        27 | 28 => v - 27,
        0 | 1 => v,
        _ => {
            return Err(AppError::Crypto(format!(
                "invalid recovery byte in signature: {v}"
            )));
        }
    };

    let recovery_id = RecoveryId::from_u8_masked(recovery_id_u8);
    let recoverable = RecoverableSignature::from_compact(&compact, recovery_id)
        .map_err(|error| AppError::Crypto(error.to_string()))?;

    Ok((recoverable, recovery_id_u8))
}

fn public_key_to_eth_address(pubkey: &PublicKey) -> String {
    let uncompressed = pubkey.serialize_uncompressed();
    let hash = Keccak256::digest(&uncompressed[1..]);
    let address = &hash[12..];
    format!("0x{}", hex::encode(address))
}

#[cfg(test)]
mod tests {
    use super::{Signer, recover_ethereum_address};

    #[test]
    fn sign_digest_recovers_expected_address() {
        let signer = Signer::from_private_key_hex(
            "0x4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49",
        )
        .expect("private key should be valid");

        let expected_address = signer.ethereum_address();
        let digest_hex = "0x7f9f7fbf7a2a26078a3cf410f2f09eb82f43efaf4b42f2f750d042f4f12a6c90";
        let signature = signer
            .sign_digest(digest_hex)
            .expect("signing should succeed");

        assert_eq!(signature.v, 27);
        assert_eq!(signature.signature_hex.len(), 132);

        let recovered = recover_ethereum_address(&signature.digest_hex, &signature.signature_hex)
            .expect("recover should succeed for signature generated by the same private key");
        assert_eq!(recovered, expected_address);
    }

    #[test]
    fn sign_digest_rejects_non_32_byte_digest() {
        let signer = Signer::from_private_key_hex(
            "0x4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49",
        )
        .expect("private key should be valid");

        let error = signer
            .sign_digest("0x1234")
            .expect_err("short digest should fail");
        assert!(
            format!("{error}").contains("invalid digest length"),
            "unexpected error: {error}"
        );
    }
}
