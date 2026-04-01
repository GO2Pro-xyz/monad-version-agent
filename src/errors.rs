use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("http error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("hex decode error: {0}")]
    Hex(#[from] hex::FromHexError),

    #[error("process `{command}` failed: {reason}")]
    ProcessFailure { command: String, reason: String },

    #[error("operation `{operation}` timed out after {timeout_secs}s")]
    ExternalTimeout {
        operation: String,
        timeout_secs: u64,
    },

    #[error("invalid command output for `{command}`: {reason}")]
    InvalidCommandOutput { command: String, reason: String },

    #[error("rpc error ({code}): {message}")]
    Rpc { code: i64, message: String },

    #[error("abi decode error: {0}")]
    AbiDecode(String),

    #[error("validator mapping not found for secp pubkey {secp_pubkey}")]
    ValidatorMappingNotFound { secp_pubkey: String },

    #[error(
        "validator mapping mismatch for validator_id={validator_id}, secp_pubkey={secp_pubkey}"
    )]
    IdentityMappingMismatch {
        validator_id: u64,
        secp_pubkey: String,
    },

    #[error("chain gateway error: {0}")]
    ChainGateway(String),

    #[error("policy error: {0}")]
    Policy(String),

    #[error("integrity error: {0}")]
    Integrity(String),

    #[error(
        "attested_at_unix {attested_at_unix} must be greater than previous on-chain timestamp {previous_onchain_timestamp}"
    )]
    NonIncreasingAttestationTimestamp {
        attested_at_unix: u64,
        previous_onchain_timestamp: u64,
    },

    #[error("crypto error: {0}")]
    Crypto(String),

    #[error("telemetry initialization failed: {0}")]
    Telemetry(String),
}

impl AppError {
    pub fn is_retriable(&self) -> bool {
        matches!(
            self,
            AppError::Http(_) | AppError::Rpc { .. } | AppError::ExternalTimeout { .. }
        )
    }
}
