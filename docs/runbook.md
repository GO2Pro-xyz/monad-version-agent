# Runbook

This runbook covers local execution and one-shot integration on a validator host.

## Host preparation

```bash
# 1) Install git and base packages
sudo apt update
sudo apt install -y git curl build-essential pkg-config libssl-dev ca-certificates

# 2) Install Rust via rustup
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 3) Load cargo into the current shell session
source "$HOME/.cargo/env"

# 4) Verify rust/cargo availability
rustc --version
cargo --version

# 5) Clone the repository
git clone https://github.com/GO2Pro-xyz/monad-version-agent.git

# 6) Enter the project directory
cd monad-version-agent
```

## Prerequisites

Verify the required binaries are available:

```bash
monad-rpc --version
monad-keystore --help >/dev/null
cargo --version
```

Optional checks:

```bash
forge --version
```

## Configure the agent

Create the runtime directory:

```bash
mkdir -p /home/monad/.monad-version-agent
chmod 700 /home/monad/.monad-version-agent
```

Install the runtime files:

```bash
cp .env.example /home/monad/.monad-version-agent/agent.env
cp bootstrap/agent-bootstrap-state.json /home/monad/.monad-version-agent/bootstrap-state.json
cp contracts/version-registry.abi.json /home/monad/.monad-version-agent/version-registry.abi.json
chmod 600 /home/monad/.monad-version-agent/agent.env
```

Set the required values in `/home/monad/.monad-version-agent/agent.env`:

- `TX_SENDER_PRIVATE_KEY`
- `REGISTRY_CONTRACT_ADDRESS`

Review `/home/monad/.monad-version-agent/bootstrap-state.json` before the first run. The defaults are enough for local `mock` mode, but production usually needs at least:

- the desired `runtime_dir`
- `chain_gateway_mode = "rpc"`
- a valid `registry_abi_path` or the default ABI at `<runtime_dir>/version-registry.abi.json`
- the correct RPC endpoint (`rpc_endpoint`)
- the right keystore and `node.toml` paths
- writable paths under `runtime_dir`

`rpc_endpoint` accepts either a full URL (`https://testnet-rpc.monad.xyz`) or host:port (`127.0.0.1:8080`). If the scheme is omitted, the agent prepends `http://`.

The agent reads the validator keystore password only from `KEYSTORE_PASSWORD`. By default it loads that value from `/home/monad/.env`, so make sure that file contains:

- `KEYSTORE_PASSWORD`

Recommended permissions:

```bash
chmod 600 /home/monad/.env
```

## First run

Build the binary:

```bash
cargo build --release
```

Install the binary:

```bash
sudo install -m 0755 target/release/validator-version-agent /usr/local/bin/validator-version-agent
```

Run one reconciliation pass:

```bash
AGENT_RUN_ONCE=true /usr/local/bin/validator-version-agent
```

What to expect on the first start:

1. The agent loads bootstrap state.
2. Missing `chain_id`, `validator_id`, and `validator_secp_pubkey` are discovered automatically.
3. The staking mapping is validated.
4. The current `monad-rpc` version is compared with the on-chain record.
5. The agent either writes the initial attestation, writes an update, or exits with no write.

For local validation without contract writes, keep `chain_gateway_mode` set to `mock`.

## Integration model

The binary is intended to be launched by an external update process:

```bash
AGENT_RUN_ONCE=true /usr/local/bin/validator-version-agent
```

Each launch performs exactly one reconciliation pass:

1. load config and cached bootstrap/state files
2. validate the current validator identity against staking
3. read the local `monad-rpc` version
4. reconcile it against the on-chain tuple state
5. either submit the required transaction or exit with no transaction

There is no internal polling loop and no bundled service unit.

## Logs and outcomes

The binary writes logs to the process output stream via `tracing`.

If `AGENT_SAVE_LOGS=true` is present in the environment or in `agent.env`, the agent also writes every run to `<runtime_dir>/logs/<unix_timestamp>.log`, where `runtime_dir` comes from bootstrap state. The logs directory is created automatically if missing.

Important final outcomes are logged explicitly:

- `run outcome=noop` when the on-chain version already matches the local version
- `run outcome=submitted` when a transaction was confirmed
- `run outcome=reconciled` when a prior submission already landed on-chain and the agent only updated local state
- `run outcome=warning-exit` when reconciliation could not safely continue

Runtime failures are logged and the process exits instead of staying resident. For integration, the caller should treat the logs as the source of truth for whether the run was a no-op, a confirmed submit, or a warning exit.

If the caller already stores child process logs, no separate log file is required. If you prefer agent-managed file persistence, use:

```bash
AGENT_RUN_ONCE=true AGENT_SAVE_LOGS=true /usr/local/bin/validator-version-agent
```

If host-level persistence should be handled externally instead, redirect both streams:

```bash
AGENT_RUN_ONCE=true /usr/local/bin/validator-version-agent >> /var/log/validator-version-agent.log 2>&1
```

## Contract test commands

Rust tests:

```bash
cargo test
```

Contract tests:

```bash
FOUNDRY_OFFLINE=true forge test
```

## Troubleshooting

### Mapping mismatch

Symptoms: the one-shot run exits after logging an identity mapping error.

Check:

1. `validator_keystore_path` and keystore password
2. local RPC reachability
3. the cached `validator_id` and `validator_secp_pubkey` in bootstrap state
4. staking precompile responses for the current validator

If the cached identity is stale, fix the underlying node or staking issue and run the binary again. The agent will refresh bootstrap state when it can validate the mapping again.

### Keystore recovery failure

Check:

1. `monad-keystore` is installed and executable
2. keystore file permissions
3. the password source

A manual recovery command is often the fastest check:

```bash
monad-keystore recover \
  --keystore-path /home/monad/monad-bft/config/id-secp \
  --password "$KEYSTORE_PASSWORD" \
  --key-type secp
```

### Version parse failure

Check the raw command output:

```bash
monad-rpc --version
```

The agent expects the first non-empty line to contain a JSON payload with `tag` and `commit`.

### RPC or contract issues

For `rpc` mode, verify:

1. `REGISTRY_CONTRACT_ADDRESS`
2. `registry_abi_path`
3. method override names in bootstrap state
4. RPC connectivity to the execution node

If a submit times out, inspect the run logs and compare the latest on-chain tuple state before retrying manual changes. The agent already performs an on-chain reconciliation before its automatic retry during the same launch.
