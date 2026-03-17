use ethers::abi::Abi;
use ethers::contract::{Contract, ContractFactory};
use ethers::core::types::{Address, Bytes, U64};
use ethers::middleware::SignerMiddleware;
use ethers::providers::{Http, Middleware, Provider};
use ethers::signers::{LocalWallet, Signer as _};
use ethers::types::H160;
use ethers::utils::Anvil;
use serde::Deserialize;
use std::fs;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use validator_version_agent::chain::contract_client::IdentityTuple;
use validator_version_agent::chain::signer::Signer;
use validator_version_agent::chain::tx_builder::{
    build_attestation_digest_hex, build_version_payload,
};
use validator_version_agent::version::monad_rpc_version::MonadRpcVersion;

const VALIDATOR_PRIVATE_KEY: &str =
    "0x4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49";
const VALIDATOR_ID: u64 = 73;
const VERSION_RAW: &str = "v0.13.0";
const VERSION_HASH: &str = "0a9cbb8227207a7b33ddf5caf7bd796e855df99f";

#[derive(Debug, Deserialize)]
struct Artifact {
    abi: serde_json::Value,
    #[serde(default)]
    bytecode: Option<ArtifactBytecode>,
    #[serde(rename = "deployedBytecode", default)]
    deployed_bytecode: Option<ArtifactBytecode>,
}

#[derive(Debug, Deserialize)]
struct ArtifactBytecode {
    object: String,
}

#[test]
fn rust_signature_is_accepted_by_solidity_contract() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime should build");

    runtime.block_on(async {
        let anvil = Anvil::new().spawn();
        let provider = Provider::<Http>::try_from(anvil.endpoint()).expect("provider should build");
        let chain_id = provider
            .get_chainid()
            .await
            .expect("chain id should be available")
            .as_u64();
        let wallet: LocalWallet = anvil.keys()[0].clone().into();
        let wallet = wallet.with_chain_id(chain_id);
        let client = Arc::new(SignerMiddleware::new(provider.clone(), wallet.clone()));

        let staking_address: Address = H160::from_low_u64_be(0x1000);
        install_mock_staking_code(&provider, staking_address).await;
        let staking_contract = load_contract(
            &client,
            staking_address,
            "contracts/out/VersionRegistry.t.sol/MockMonadStaking.json",
        );

        let validator_secp_pubkey = derive_compressed_pubkey_hex(VALIDATOR_PRIVATE_KEY);
        let validator_secp_pubkey_bytes = decode_hex(&validator_secp_pubkey);

        let staking_setter = staking_contract
            .method::<_, ()>(
                "setValidatorSecp",
                (VALIDATOR_ID, validator_secp_pubkey_bytes.clone()),
            )
            .expect("setValidatorSecp call should build");
        let pending = staking_setter
            .send()
            .await
            .expect("setValidatorSecp send should succeed");
        let receipt = pending
            .await
            .expect("setValidatorSecp receipt should resolve")
            .expect("setValidatorSecp receipt should exist");
        assert_eq!(receipt.status, Some(U64::from(1)));

        let registry = deploy_registry(&client, wallet.address()).await;
        let registry_address = registry.address();
        let registry_contract_address_hex = format!("{registry_address:#x}");

        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("unix time should be available")
            .as_secs();
        let payload = build_version_payload(
            &MonadRpcVersion {
                monad_rpc_tag: VERSION_RAW.to_string(),
                monad_rpc_commit: VERSION_HASH.to_string(),
                raw_output_line: "".to_string(),
            },
            now_unix,
        )
        .expect("payload should build");

        let nonce = registry
            .method::<_, u64>(
                "getNextNonce",
                (VALIDATOR_ID, validator_secp_pubkey_bytes.clone()),
            )
            .expect("getNextNonce call should build")
            .call()
            .await
            .expect("getNextNonce should succeed");
        let deadline_unix = now_unix + 300;

        let identity = IdentityTuple {
            validator_id: VALIDATOR_ID,
            validator_secp_pubkey: validator_secp_pubkey.clone(),
        };
        let digest_hex = build_attestation_digest_hex(
            &identity,
            &payload,
            &registry_contract_address_hex,
            chain_id,
            nonce,
            deadline_unix,
        )
        .expect("digest should build");

        let signer = Signer::from_private_key_hex(VALIDATOR_PRIVATE_KEY)
            .expect("validator private key should be valid");
        let signature = signer
            .sign_digest(&digest_hex)
            .expect("digest should be signed");
        let signature_bytes = decode_hex(&signature.signature_hex);

        let attest_call = registry
            .method::<_, ()>(
                "attestFirst",
                (
                    VALIDATOR_ID,
                    validator_secp_pubkey_bytes.clone(),
                    payload.attested_at_unix,
                    payload.monad_rpc_tag.clone(),
                    payload.monad_rpc_commit.clone(),
                    nonce,
                    deadline_unix,
                    signature_bytes,
                ),
            )
            .expect("attestFirst call should build");
        let pending = attest_call
            .send()
            .await
            .expect("attestFirst send should succeed");
        let receipt = pending
            .await
            .expect("attestFirst receipt should resolve")
            .expect("attestFirst receipt should exist");
        assert_eq!(receipt.status, Some(U64::from(1)));

        let is_attested = registry
            .method::<_, bool>(
                "hasAttestFirst",
                (VALIDATOR_ID, validator_secp_pubkey_bytes.clone()),
            )
            .expect("hasAttestFirst call should build")
            .call()
            .await
            .expect("hasAttestFirst should succeed");
        assert!(is_attested);

        let latest = registry
            .method::<_, (u64, String, String)>(
                "getLatestVersion",
                (VALIDATOR_ID, validator_secp_pubkey_bytes),
            )
            .expect("getLatestVersion call should build")
            .call()
            .await
            .expect("getLatestVersion should succeed");
        assert_eq!(latest.0, payload.attested_at_unix);
        assert_eq!(latest.1, payload.monad_rpc_tag);
        assert_eq!(latest.2, payload.monad_rpc_commit);
    });
}

fn load_artifact(path: &str) -> Artifact {
    let content = fs::read_to_string(path).expect("artifact file should be readable");
    serde_json::from_str(&content).expect("artifact json should parse")
}

fn load_contract<M: Middleware + 'static>(
    client: &Arc<M>,
    address: Address,
    artifact_path: &str,
) -> Contract<M> {
    let artifact = load_artifact(artifact_path);
    let abi: Abi = serde_json::from_value(artifact.abi).expect("abi should parse");
    Contract::new(address, abi, client.clone())
}

async fn install_mock_staking_code(provider: &Provider<Http>, staking_address: Address) {
    let artifact = load_artifact("contracts/out/VersionRegistry.t.sol/MockMonadStaking.json");
    let runtime_bytecode = artifact
        .deployed_bytecode
        .expect("mock staking deployed bytecode should exist")
        .object;
    let _: serde_json::Value = provider
        .request(
            "anvil_setCode",
            serde_json::json!([format!("{staking_address:#x}"), runtime_bytecode]),
        )
        .await
        .expect("anvil_setCode should succeed");
}

async fn deploy_registry<M: Middleware + 'static>(
    client: &Arc<M>,
    initial_owner: Address,
) -> Contract<M> {
    let artifact = load_artifact("contracts/out/VersionRegistry.sol/VersionRegistry.json");
    let abi: Abi = serde_json::from_value(artifact.abi).expect("registry abi should parse");
    let bytecode_hex = artifact
        .bytecode
        .expect("registry bytecode should exist")
        .object;
    let bytecode = decode_hex(&bytecode_hex);
    let factory = ContractFactory::new(abi, bytecode, client.clone());
    factory
        .deploy(initial_owner)
        .expect("registry deployment tx should be created")
        .send()
        .await
        .expect("registry should deploy")
}

fn derive_compressed_pubkey_hex(private_key_hex: &str) -> String {
    let normalized = private_key_hex.trim().trim_start_matches("0x");
    let decoded = hex::decode(normalized).expect("private key hex should decode");
    let private_key: [u8; 32] = decoded
        .as_slice()
        .try_into()
        .expect("private key should be 32 bytes");
    let secret_key =
        secp256k1::SecretKey::from_byte_array(private_key).expect("secret key should be valid");
    let secp = secp256k1::Secp256k1::new();
    let pubkey = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    format!("0x{}", hex::encode(pubkey.serialize()))
}

fn decode_hex(raw_hex: &str) -> Bytes {
    let normalized = raw_hex.trim().trim_start_matches("0x");
    Bytes::from(hex::decode(normalized).expect("hex should decode"))
}
