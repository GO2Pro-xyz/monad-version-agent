use crate::errors::AppError;
use crate::resilience::{RetryPolicy, retry_blocking, run_command_with_timeout};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const KEYSTORE_RECOVER_TIMEOUT_SECS: u64 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredSecpPubKey {
    pub compressed_pubkey: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredSecpMaterial {
    pub private_key_hex: String,
    pub compressed_pubkey: String,
}

pub struct KeystoreRecoverer {
    monad_keystore_binary: String,
}

impl KeystoreRecoverer {
    pub fn new(monad_keystore_binary: String) -> Self {
        Self {
            monad_keystore_binary,
        }
    }

    pub fn recover_secp_pubkey(
        &self,
        keystore_path: &Path,
        password: &str,
    ) -> Result<RecoveredSecpPubKey, AppError> {
        let stdout = self.run_recover_command(keystore_path, password)?;
        let compressed_pubkey = parse_secp_pubkey_from_recover_output(&stdout)?;
        Ok(RecoveredSecpPubKey { compressed_pubkey })
    }

    pub fn recover_secp_material(
        &self,
        keystore_path: &Path,
        password: &str,
    ) -> Result<RecoveredSecpMaterial, AppError> {
        let stdout = self.run_recover_command(keystore_path, password)?;
        parse_recovered_secp_material(&stdout)
    }

    fn run_recover_command(
        &self,
        keystore_path: &Path,
        password: &str,
    ) -> Result<String, AppError> {
        retry_blocking(
            "monad-keystore recover",
            RetryPolicy::standard_external(),
            |error| matches!(error, AppError::ExternalTimeout { .. }),
            || {
                let mut command = Command::new(&self.monad_keystore_binary);
                command
                    .arg("recover")
                    .arg("--keystore-path")
                    .arg(keystore_path)
                    .arg("--password")
                    .arg(password)
                    .arg("--key-type")
                    .arg("secp");

                let output = run_command_with_timeout(
                    &mut command,
                    "monad-keystore recover",
                    Duration::from_secs(KEYSTORE_RECOVER_TIMEOUT_SECS),
                )?;

                if !output.status.success() {
                    return Err(AppError::ProcessFailure {
                        command: "monad-keystore recover".to_string(),
                        reason: String::from_utf8_lossy(&output.stderr).trim().to_string(),
                    });
                }

                Ok(String::from_utf8_lossy(&output.stdout).into_owned())
            },
        )
    }
}

pub fn parse_recovered_secp_material(output: &str) -> Result<RecoveredSecpMaterial, AppError> {
    let private_key_hex = parse_secp_private_key_from_recover_output(output)?;
    let compressed_pubkey = parse_secp_pubkey_from_recover_output(output)?;
    Ok(RecoveredSecpMaterial {
        private_key_hex,
        compressed_pubkey,
    })
}

pub fn parse_secp_pubkey_from_recover_output(output: &str) -> Result<String, AppError> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Secp public key:"))
        .ok_or_else(|| AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "missing `Secp public key:` line".to_string(),
        })?;

    let Some((_, raw_key)) = line.split_once(':') else {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "invalid `Secp public key:` format".to_string(),
        });
    };

    normalize_compressed_secp_pubkey(raw_key)
}

pub fn parse_secp_private_key_from_recover_output(output: &str) -> Result<String, AppError> {
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("Secp private key:"))
        .ok_or_else(|| AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "missing `Secp private key:` line".to_string(),
        })?;

    let Some((_, raw_key)) = line.split_once(':') else {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "invalid `Secp private key:` format".to_string(),
        });
    };

    normalize_secp_private_key(raw_key)
}

pub fn normalize_compressed_secp_pubkey(raw_key: &str) -> Result<String, AppError> {
    let key = raw_key.trim().trim_start_matches("0x").to_ascii_lowercase();
    if key.len() != 66 {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: format!("unexpected secp pubkey length {}, expected 66", key.len()),
        });
    }
    if !(key.starts_with("02") || key.starts_with("03")) {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "compressed secp pubkey must start with 02 or 03".to_string(),
        });
    }
    if !key.chars().all(|character| character.is_ascii_hexdigit()) {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "compressed secp pubkey must be hex".to_string(),
        });
    }
    Ok(format!("0x{key}"))
}

pub fn normalize_secp_private_key(raw_key: &str) -> Result<String, AppError> {
    let key = raw_key.trim().trim_start_matches("0x").to_ascii_lowercase();
    if key.len() != 64 {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: format!(
                "unexpected secp private key length {}, expected 64",
                key.len()
            ),
        });
    }
    if !key.chars().all(|character| character.is_ascii_hexdigit()) {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "secp private key must be hex".to_string(),
        });
    }
    if key.chars().all(|character| character == '0') {
        return Err(AppError::InvalidCommandOutput {
            command: "monad-keystore recover".to_string(),
            reason: "secp private key cannot be zero".to_string(),
        });
    }
    Ok(format!("0x{key}"))
}

#[cfg(test)]
mod tests {
    use super::{
        parse_recovered_secp_material, parse_secp_private_key_from_recover_output,
        parse_secp_pubkey_from_recover_output,
    };

    #[test]
    fn parse_recover_output_extracts_pubkey() {
        let output = r#"
Recovering secret from keystore file...
Keystore version: v2 (Direct IKM)
Keystore secret: 0000
Secp private key: 4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49
Secp public key: 025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242
"#;

        let pubkey = parse_secp_pubkey_from_recover_output(output).expect("expected valid pubkey");
        assert_eq!(
            pubkey,
            "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242"
        );
    }

    #[test]
    fn parse_recover_output_extracts_private_key() {
        let output = r#"
Recovering secret from keystore file...
Keystore version: v2 (Direct IKM)
Keystore secret: 0000
Secp private key: 4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49
Secp public key: 025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242
"#;

        let private_key =
            parse_secp_private_key_from_recover_output(output).expect("expected private key");
        assert_eq!(
            private_key,
            "0x4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49"
        );
    }

    #[test]
    fn parse_recover_output_extracts_full_material() {
        let output = r#"
Recovering secret from keystore file...
Keystore version: v2 (Direct IKM)
Keystore secret: 0000
Secp private key: 4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49
Secp public key: 025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242
"#;

        let material = parse_recovered_secp_material(output).expect("expected full material");
        assert_eq!(
            material.private_key_hex,
            "0x4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49"
        );
        assert_eq!(
            material.compressed_pubkey,
            "0x025f90fdc4f1ebe1a8939578d7f1ce53ecda08b18dda80aea9abe1e6a4546c3242"
        );
    }
}
