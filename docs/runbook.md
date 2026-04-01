# Runbook

This runbook covers deployment and one-shot execution for the Release Code Framework agent.

## Host Preparation

```bash
sudo apt update
sudo apt install -y git curl build-essential pkg-config libssl-dev ca-certificates
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
rustc --version
cargo --version
```

## Prerequisites

Verify required binaries:

```bash
monad-keystore --help >/dev/null
cargo --version
```

Optional:

```bash
forge --version
```

## Configure Runtime

```bash
mkdir -p /home/monad/.monad-version-agent
chmod 700 /home/monad/.monad-version-agent
cp .env.example /home/monad/.monad-version-agent/agent.env
cp bootstrap/agent-bootstrap-state.json /home/monad/.monad-version-agent/bootstrap-state.json
cp contracts/version-registry.abi.json /home/monad/.monad-version-agent/version-registry.abi.json
chmod 600 /home/monad/.monad-version-agent/agent.env
```

Set required env values in `/home/monad/.monad-version-agent/agent.env`:

- `TX_SENDER_PRIVATE_KEY`
- `REGISTRY_CONTRACT_ADDRESS`

Ensure `/home/monad/.env` contains:

- `KEYSTORE_PASSWORD`

Recommended permissions:

```bash
chmod 600 /home/monad/.env
```

## Policy File

Installer writes policy to:

- `/home/monad/.monad-version-agent/update-policy.json`

Expected schema:

```json
{
  "schema_version": 1,
  "release_tag": "v1.2.3",
  "release_hash": "0a9cbb8227207a7b33ddf5caf7bd796e855df99f",
  "color_code": "red",
  "policy_mode": "hold",
  "ttl_hours": 48,
  "updated_at": "1774855499"
}
```

## First Build and Run

```bash
cargo build --release
sudo install -m 0755 target/release/validator-version-agent /usr/local/bin/validator-version-agent
/usr/local/bin/validator-version-agent
```

## Execution Model

Each launch performs one full pass and exits:

1. load config and identity
2. read and validate `update-policy.json`
3. enqueue only if `updated_at` is strictly increasing
4. process queue from head only
5. submit eligible head entries
6. dequeue only after `getLatestVersion` confirms exact version
7. exit

If the queue head still requires waiting (`release_at_unix` not reached), agent exits immediately. No internal waiting loop is used.

## Logs and Outcomes

Process logs are emitted through `tracing`.

Optional file persistence:

```bash
AGENT_SAVE_LOGS=true /usr/local/bin/validator-version-agent
```

Main outcomes to watch:

- `run outcome=noop` (queue empty)
- `run outcome=waiting` (head not releasable yet)
- `queue head submitted ...` (transaction confirmed)
- `safe dequeue ...` (on-chain confirmation + removal)
- `run outcome=warning-exit ...` (safe stop on unresolved condition)

## Testing

Rust tests:

```bash
cargo test
```

Contract tests:

```bash
FOUNDRY_OFFLINE=true forge test
```

## Troubleshooting

### Policy parse errors

Check:

- file exists at configured `update_policy_path`
- valid JSON
- supported `schema_version`
- non-empty `release_tag` and hex `release_hash`
- valid enum values for `color_code` and `policy_mode`

### Queue does not advance

Check head entry:

- whether `release_at_unix` is in the future
- integrity validity (`payload_hash`, signature, signer identity)
- whether on-chain already has the exact payload
- whether the head was quarantined into `<runtime_dir>/release-queue-problematic.json`

For a quarantined record, review:

- `secp_pub_key` used for signing
- full queue snapshot fields (`payload`, `payload_hash`, `signature`, `metadata`, `status`)
- `integrity_error` reason

### Signature / identity mismatch

Check:

- `validator_keystore_path`
- `KEYSTORE_PASSWORD`
- staking mapping for validator tuple
- recovered secp pubkey against bootstrap identity

### RPC / contract issues

For `rpc` mode validate:

- `REGISTRY_CONTRACT_ADDRESS`
- `registry_abi_path`
- method override names
- node RPC connectivity and confirmation behavior
