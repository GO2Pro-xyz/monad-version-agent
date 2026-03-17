# Validator Version Agent

Validator Version Agent is a Rust one-shot binary that compares the local `monad-rpc` version with the on-chain registry state and either submits the required attestation/update or exits without writing.

## Current Status

The binary lifecycle and send path are implemented.

- Binary lifecycle, state management, version parsing, keystore recovery, and staking identity checks are implemented.
- Off-chain signing primitives for 32-byte digest are implemented (`r,s,v` recoverable ECDSA).
- One-shot reconciliation builds digest + nonce + deadline and signs before each submit.
- Chain gateway supports both:
  - `mock` mode (file-backed local simulator)
  - `rpc` mode (real EVM contract calls through ABI)
- `VersionRegistry` Solidity contract is implemented with immutable staking-precompile verification, per-tuple nonce protection, signed deadlines, monotonic timestamp enforcement, and two-step ownership transfer.
- Scenario-based startup reconciliation tests are included.

## Version Mapping Contract

The binary enforces the agreed mapping:

- `version_raw = tag`
- `version_hash = commit`

Parsed from:

```bash
monad-rpc --version
```

## Configuration

Copy `.env.example` to `/home/monad/.monad-version-agent/agent.env` and set required values.

Manual required variables in `agent.env`:

- `TX_SENDER_PRIVATE_KEY`
- `REGISTRY_CONTRACT_ADDRESS`

Non-manual runtime/default settings are loaded from:

- `/home/monad/.monad-version-agent/bootstrap-state.json`

On first start, the agent updates bootstrap identity fields automatically:

- `chain_id` (from node.toml)
- `validator_secp_pubkey` (from keystore recover)
- `validator_id` (from staking lookup by secp pubkey)

Bootstrap location can be overridden with `AGENT_BOOTSTRAP_STATE_PATH`.

The bootstrap state defines `runtime_dir`. By default it is `/home/monad/.monad-version-agent`, and the agent derives these paths from it unless an explicit override is set in bootstrap:

- `registry_abi_path` -> `<runtime_dir>/version-registry.abi.json`
- `state_path` -> `<runtime_dir>/agent-state.json`
- `mock_chain_state_path` -> `<runtime_dir>/mock-chain-state.json`
- logs -> `<runtime_dir>/logs/<unix_timestamp>.log`

`state_path` stores update-tracking metadata (observed/on-chain versions, sync timestamps, tx hashes, and pending attestation payload fields).

The keystore password is read from `KEYSTORE_PASSWORD`. By default the agent reads that value from `/home/monad/.env`.

Optional runtime flag:

- `AGENT_SAVE_LOGS=true` writes each run to `<runtime_dir>/logs/<unix_timestamp>.log`

The bootstrap state also controls `attestation_deadline_window_secs`, which defines how far into the future each submit attempt pushes `deadline_unix` from the current send time.

If `chain_gateway_mode=rpc` in bootstrap state, method names can be overridden with:

- `registry_method_is_attested`
- `registry_method_latest_version`
- `registry_method_next_nonce`
- `registry_method_attest_first`
- `registry_method_attest_update`

## Run

Run one reconciliation pass:

```bash
AGENT_RUN_ONCE=true cargo run
```

The binary always performs a single reconciliation pass:

- load config and cached identity/bootstrap data
- read local `monad-rpc --version`
- compare local and on-chain version state
- submit `attestFirst` or `attestUpdate` if required
- or exit with no transaction if the registry is already up to date

## Test

```bash
cargo test
```

Contract tests:

```bash
FOUNDRY_OFFLINE=true forge test
```

## Operations

Project docs:

- [Architecture](docs/architecture.md)
- [Runbook](docs/runbook.md)
- [Version Registry](docs/version-registry.md)

Logs are emitted to the process output stream through `tracing`. For Foundation-style integration, the recommended pattern is to capture `stdout`/`stderr` in the caller. If file persistence is needed on the host, set `AGENT_SAVE_LOGS=true`; the agent will create `<runtime_dir>/logs/` from bootstrap if needed and write one log file per run.
