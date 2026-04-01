use crate::config::bootstrap::{BootstrapState, BootstrapStore};
use crate::errors::AppError;
use crate::keystore::recover::{KeystoreRecoverer, normalize_compressed_secp_pubkey};
use crate::staking::precompile_client::StakingPrecompileClient;
use crate::staking::validator_lookup::ValidatorLookupService;
use reqwest::Url;
use std::env;
use std::path::{Path, PathBuf};

const DEFAULT_AGENT_ENV_PATH: &str = "/home/monad/.monad-version-agent/agent.env";
const DEFAULT_BOOTSTRAP_STATE_PATH: &str = "/home/monad/.monad-version-agent/bootstrap-state.json";
const DEFAULT_KEYSTORE_ENV_PATH: &str = "/home/monad/.env";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainGatewayMode {
    Mock,
    Rpc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicySourceMode {
    Installer,
}

#[derive(Debug, Clone)]
pub struct RegistryMethodConfig {
    pub is_attested: String,
    pub latest_version: String,
    pub next_nonce: String,
    pub attest_first: String,
    pub attest_update: String,
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    // Transaction sender scope
    pub tx_sender_private_key: String,

    // Monad node scope
    pub rpc_endpoint: String,
    pub chain_id: u64,
    pub node_toml_path: PathBuf,

    // Validator identity scope
    pub validator_id: u64,
    pub validator_secp_pubkey: String,
    pub validator_keystore_path: PathBuf,
    pub validator_keystore_password: String,
    pub validator_keystore_binary: String,

    // Contract scope
    pub version_registry_contract_address: String,
    pub chain_gateway_mode: ChainGatewayMode,
    pub policy_source_mode: PolicySourceMode,
    pub registry_abi_path: PathBuf,
    pub registry_method_config: RegistryMethodConfig,

    // Agent runtime scope
    pub confirmation_timeout_secs: u64,
    pub attestation_deadline_window_secs: u64,
    pub release_ttl_cap_hours: u64,
    pub update_policy_path: PathBuf,
    pub release_queue_path: PathBuf,
    pub mock_chain_state_path: PathBuf,
    pub bootstrap_state_path: PathBuf,
}

impl AgentConfig {
    pub fn load() -> Result<Self, AppError> {
        preload_default_env_files();

        // Mandatory manual configuration
        let tx_sender_private_key =
            required_env_any(&["TX_SENDER_PRIVATE_KEY", "GAS_PAYER_PRIVATE_KEY"])?;
        let version_registry_contract_address = required_env_any(&[
            "REGISTRY_CONTRACT_ADDRESS",
            "VERSION_REGISTRY_CONTRACT_ADDRESS",
        ])?;

        let bootstrap_state_path = bootstrap_state_path_from_env();
        let bootstrap_store = BootstrapStore::new(bootstrap_state_path.clone());
        let mut bootstrap_state = bootstrap_store.load_or_default()?;
        let rpc_endpoint = normalize_rpc_endpoint(&bootstrap_state.rpc_endpoint)?;
        bootstrap_state.rpc_endpoint = rpc_endpoint.clone();

        let validator_keystore_password = read_keystore_password()?;

        let (chain_id, validator_id, validator_secp_pubkey) = resolve_bootstrap_identity(
            &mut bootstrap_state,
            &validator_keystore_password,
            &rpc_endpoint,
        )?;

        bootstrap_store.save_atomic(&bootstrap_state)?;

        let chain_gateway_mode = parse_chain_gateway_mode(&bootstrap_state.chain_gateway_mode)?;
        let policy_source_mode = parse_policy_source_mode(&bootstrap_state.policy_source)?;

        Ok(Self {
            tx_sender_private_key,
            rpc_endpoint,
            chain_id,
            node_toml_path: PathBuf::from(bootstrap_state.monad_node_toml_path.clone()),
            validator_id,
            validator_secp_pubkey,
            validator_keystore_path: PathBuf::from(bootstrap_state.validator_keystore_path.clone()),
            validator_keystore_password,
            validator_keystore_binary: bootstrap_state.validator_keystore_binary.clone(),
            version_registry_contract_address,
            chain_gateway_mode,
            policy_source_mode,
            registry_abi_path: PathBuf::from(bootstrap_state.resolved_registry_abi_path()),
            registry_method_config: RegistryMethodConfig {
                is_attested: bootstrap_state.registry_method_is_attested.clone(),
                latest_version: bootstrap_state.registry_method_latest_version.clone(),
                next_nonce: bootstrap_state.registry_method_next_nonce.clone(),
                attest_first: bootstrap_state.registry_method_attest_first.clone(),
                attest_update: bootstrap_state.registry_method_attest_update.clone(),
            },
            confirmation_timeout_secs: bootstrap_state.confirmation_timeout_secs,
            attestation_deadline_window_secs: bootstrap_state.attestation_deadline_window_secs,
            release_ttl_cap_hours: bootstrap_state.release_ttl_cap_hours,
            update_policy_path: PathBuf::from(bootstrap_state.resolved_update_policy_path()),
            release_queue_path: PathBuf::from(bootstrap_state.resolved_release_queue_path()),
            mock_chain_state_path: PathBuf::from(bootstrap_state.resolved_mock_chain_state_path()),
            bootstrap_state_path,
        })
    }

    pub fn resolved_rpc_endpoint(&self) -> &str {
        self.rpc_endpoint.as_str()
    }
}

fn resolve_bootstrap_identity(
    bootstrap_state: &mut BootstrapState,
    validator_keystore_password: &str,
    rpc_endpoint: &str,
) -> Result<(u64, u64, String), AppError> {
    let node_toml_path = Path::new(&bootstrap_state.monad_node_toml_path);
    let chain_id = match bootstrap_state.chain_id {
        Some(value) => value,
        None => {
            let discovered = read_chain_id_from_node_toml(node_toml_path)?;
            bootstrap_state.chain_id = Some(discovered);
            discovered
        }
    };

    // Keystore secp pubkey is always the source of truth.
    let recoverer = KeystoreRecoverer::new(bootstrap_state.validator_keystore_binary.clone());
    let recovered = recoverer.recover_secp_pubkey(
        Path::new(&bootstrap_state.validator_keystore_path),
        validator_keystore_password,
    )?;
    let validator_secp_pubkey = normalize_compressed_secp_pubkey(&recovered.compressed_pubkey)?;
    bootstrap_state.validator_secp_pubkey = Some(validator_secp_pubkey.clone());

    let lookup_service =
        ValidatorLookupService::new(StakingPrecompileClient::new(rpc_endpoint.to_string()));

    let validator_id = match bootstrap_state.validator_id {
        Some(cached_id)
            if lookup_service.validate_mapping(cached_id, &validator_secp_pubkey)? =>
        {
            cached_id
        }
        _ => lookup_service
            .resolve_validator_id(&validator_secp_pubkey, bootstrap_state.validator_id)?,
    };

    if bootstrap_state.chain_id != Some(chain_id) {
        bootstrap_state.chain_id = Some(chain_id);
    }
    bootstrap_state.validator_secp_pubkey = Some(validator_secp_pubkey.clone());
    bootstrap_state.validator_id = Some(validator_id);

    Ok((chain_id, validator_id, validator_secp_pubkey))
}

fn read_chain_id_from_node_toml(path: &Path) -> Result<u64, AppError> {
    if !path.exists() {
        return Err(AppError::Config(format!(
            "missing node.toml file for chain id discovery: {}",
            path.display()
        )));
    }

    let contents = std::fs::read_to_string(path)?;
    parse_chain_id_from_node_toml_contents(&contents).map_err(|reason| {
        AppError::Config(format!(
            "failed to parse chain_id from `{}`: {reason}",
            path.display()
        ))
    })
}

fn parse_chain_id_from_node_toml_contents(contents: &str) -> Result<u64, String> {
    for line in contents.lines() {
        let line_without_comment = line.split('#').next().unwrap_or("").trim();
        if line_without_comment.is_empty() {
            continue;
        }

        let Some((key, raw_value)) = line_without_comment.split_once('=') else {
            continue;
        };

        if key.trim() != "chain_id" {
            continue;
        }

        let value = raw_value.trim().trim_matches('"').trim_matches('\'');
        if value.is_empty() {
            return Err("chain_id is empty".to_string());
        }

        return value
            .parse::<u64>()
            .map_err(|error| format!("invalid chain_id `{value}`: {error}"));
    }

    Err("chain_id key is not present".to_string())
}

fn read_keystore_password() -> Result<String, AppError> {
    if let Ok(value) = env::var("KEYSTORE_PASSWORD") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }

    if let Some(value) =
        read_key_from_env_file(Path::new(DEFAULT_KEYSTORE_ENV_PATH), "KEYSTORE_PASSWORD")?
    {
        return Ok(value);
    }

    Err(AppError::Config(format!(
        "missing KEYSTORE_PASSWORD (export it or define it in `{DEFAULT_KEYSTORE_ENV_PATH}`)"
    )))
}

pub fn preload_default_env_files() {
    let _ = dotenvy::dotenv();
    let _ = dotenvy::from_path(DEFAULT_AGENT_ENV_PATH);
}

pub fn bootstrap_state_path_from_env() -> PathBuf {
    PathBuf::from(read_env_or_default_any(
        &["AGENT_BOOTSTRAP_STATE_PATH"],
        DEFAULT_BOOTSTRAP_STATE_PATH,
    ))
}

fn read_key_from_env_file(path: &Path, key: &str) -> Result<Option<String>, AppError> {
    if !path.exists() {
        return Ok(None);
    }

    let contents = std::fs::read_to_string(path)?;
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let Some((raw_key, raw_value)) = line.split_once('=') else {
            continue;
        };
        if raw_key.trim() != key {
            continue;
        }

        let value = raw_value.trim().trim_matches('"').trim_matches('\'');
        if !value.is_empty() {
            return Ok(Some(value.to_string()));
        }
    }

    Ok(None)
}

fn required_env_any(keys: &[&str]) -> Result<String, AppError> {
    for key in keys {
        if let Ok(value) = env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_string());
            }
        }
    }

    Err(AppError::Config(format!(
        "missing required env (one of: {})",
        keys.join(", ")
    )))
}

fn read_env_or_default_any(keys: &[&str], default: &str) -> String {
    for key in keys {
        if let Ok(value) = env::var(key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }

    default.to_string()
}

fn parse_chain_gateway_mode(raw: &str) -> Result<ChainGatewayMode, AppError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mock" => Ok(ChainGatewayMode::Mock),
        "rpc" | "onchain" => Ok(ChainGatewayMode::Rpc),
        value => Err(AppError::Config(format!(
            "invalid chain_gateway_mode `{value}` in bootstrap state: expected `mock` or `rpc`"
        ))),
    }
}

fn parse_policy_source_mode(raw: &str) -> Result<PolicySourceMode, AppError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "installer" => Ok(PolicySourceMode::Installer),
        value => Err(AppError::Config(format!(
            "invalid policy_source `{value}` in bootstrap state: expected `installer`"
        ))),
    }
}

fn normalize_rpc_endpoint(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::Config(
            "rpc_endpoint in bootstrap state cannot be empty".to_string(),
        ));
    }

    let endpoint = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };

    let parsed = Url::parse(&endpoint).map_err(|error| {
        AppError::Config(format!(
            "invalid rpc_endpoint `{}` in bootstrap state: {}",
            trimmed, error
        ))
    })?;

    match parsed.scheme() {
        "http" | "https" => {}
        scheme => {
            return Err(AppError::Config(format!(
                "invalid rpc_endpoint scheme `{scheme}` in bootstrap state: expected http or https"
            )));
        }
    }

    if parsed.host_str().is_none() {
        return Err(AppError::Config(format!(
            "invalid rpc_endpoint `{}` in bootstrap state: missing host",
            trimmed
        )));
    }

    Ok(endpoint)
}

#[cfg(test)]
mod tests {
    use super::{
        normalize_rpc_endpoint, parse_chain_id_from_node_toml_contents, read_key_from_env_file,
    };
    use std::path::PathBuf;

    #[test]
    fn parse_chain_id_from_node_toml_content() {
        let contents = r#"
# Monad node config
rpc_port = 8080
chain_id = 10143
"#;

        let chain_id =
            parse_chain_id_from_node_toml_contents(contents).expect("chain_id should parse");
        assert_eq!(chain_id, 10143);
    }

    #[test]
    fn parse_chain_id_from_node_toml_content_with_quotes_and_comment() {
        let contents = r#"
chain_id = "10143" # local chain
"#;

        let chain_id =
            parse_chain_id_from_node_toml_contents(contents).expect("chain_id should parse");
        assert_eq!(chain_id, 10143);
    }

    #[test]
    fn parse_chain_id_from_node_toml_content_rejects_missing_key() {
        let error = parse_chain_id_from_node_toml_contents("rpc_port = 8080")
            .expect_err("missing chain_id should fail");
        assert!(error.contains("chain_id key is not present"));
    }

    #[test]
    fn read_key_from_env_file_extracts_only_requested_key() {
        let temp_path = PathBuf::from(format!(
            "/tmp/validator-version-agent-env-test-{}-{}.env",
            std::process::id(),
            "keystore"
        ));
        std::fs::write(
            &temp_path,
            "OTHER_KEY=value\nKEYSTORE_PASSWORD=secret-value\n",
        )
        .expect("temp env file should be written");

        let value = read_key_from_env_file(&temp_path, "KEYSTORE_PASSWORD")
            .expect("env file read should succeed");
        assert_eq!(value.as_deref(), Some("secret-value"));

        let _ = std::fs::remove_file(temp_path);
    }

    #[test]
    fn normalize_rpc_endpoint_adds_http_for_host_port() {
        let normalized =
            normalize_rpc_endpoint("127.0.0.1:8080").expect("host:port endpoint should be valid");
        assert_eq!(normalized, "http://127.0.0.1:8080");
    }

    #[test]
    fn normalize_rpc_endpoint_keeps_https_without_port() {
        let normalized = normalize_rpc_endpoint("https://testnet-rpc.monad.xyz")
            .expect("https endpoint should be valid");
        assert_eq!(normalized, "https://testnet-rpc.monad.xyz");
    }

    #[test]
    fn normalize_rpc_endpoint_keeps_https_with_port() {
        let normalized = normalize_rpc_endpoint("https://testnet-rpc.monad.xyz:8443")
            .expect("https endpoint with port should be valid");
        assert_eq!(normalized, "https://testnet-rpc.monad.xyz:8443");
    }

    #[test]
    fn normalize_rpc_endpoint_rejects_invalid_url() {
        let error = normalize_rpc_endpoint("http://").expect_err("invalid endpoint should fail");
        assert!(format!("{error}").contains("invalid rpc_endpoint"));
    }
}
