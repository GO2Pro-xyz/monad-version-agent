# Architecture

`validator-version-agent` is a one-shot reconciliation binary that reads the local `monad-rpc` version and publishes the required on-chain `VersionRegistry` write only when the registry is stale.

The repository keeps four pieces in sync:

- the local Monad node
- the validator secp keystore
- the staking precompile
- the version registry contract

## Components

- `validator-version-agent` is the Rust binary that reads the local version, resolves validator identity, signs payloads, and submits writes.
- The tx sender EOA pays gas for contract calls. It is operational infrastructure, not the source of validator authority.
- `VersionRegistry` stores the latest accepted record for each validator identity tuple and verifies signatures against staking data.
- The staking precompile at `0x0000000000000000000000000000000000001000` is the source of truth for `validator_id -> secp_pubkey`.

## Identity model

The canonical validator identity is the tuple:

- `validator_id`
- `validator_secp_pubkey`

The agent does not send anything unless that tuple is valid at send time.

Identity resolution and validation works like this:

1. Recover the compressed secp256k1 public key from `monad-keystore recover`.
2. Compare it with the configured or cached `validator_secp_pubkey`.
3. Validate the `validator_id <-> validator_secp_pubkey` mapping through staking.
4. If the cached `validator_id` is missing or stale, scan the consensus valset and resolve it again.

Any mismatch blocks the send path.

## Version source

The only accepted version source is:

```bash
monad-rpc --version
```

The parser expects the JSON payload embedded in the first non-empty output line and maps fields exactly as follows:

- `tag -> monad_rpc_tag -> version_raw`
- `commit -> monad_rpc_commit -> version_hash`

Example:

```text
monad-rpc {"commit":"0a9cbb8227207a7b33ddf5caf7bd796e855df99f","tag":"v0.13.0","branch":"","modified":true}
```

## Configuration

Configuration is split between `agent.env` and bootstrap state.

Manual values live in `/home/monad/.monad-version-agent/agent.env`:

- `TX_SENDER_PRIVATE_KEY`
- `REGISTRY_CONTRACT_ADDRESS`

Runtime defaults and cached discovery data live in `/home/monad/.monad-version-agent/bootstrap-state.json` by default. Override the path with `AGENT_BOOTSTRAP_STATE_PATH` when needed.

Bootstrap state controls:

- `runtime_dir`
- local RPC endpoint (`rpc_endpoint`)
- `monad-rpc` and `monad-keystore` binary paths
- `node.toml` path for `chain_id` discovery
- keystore path
- chain gateway mode: `mock` or `rpc`
- registry ABI path and method overrides
- confirmation timeout and signed deadline window
- derived state/log locations

`rpc_endpoint` accepts either a full URL (`https://testnet-rpc.monad.xyz`) or host:port (`127.0.0.1:8080`). If the scheme is omitted, the agent prepends `http://`.

Unless explicitly overridden, these paths are derived from `runtime_dir`:

- `registry_abi_path` -> `<runtime_dir>/version-registry.abi.json`
- `state_path` -> `<runtime_dir>/agent-state.json`
- `mock_chain_state_path` -> `<runtime_dir>/mock-chain-state.json`
- logs -> `<runtime_dir>/logs/<unix_timestamp>.log`

On first start, the agent fills missing identity fields and writes them back to bootstrap state:

- `chain_id`
- `validator_id`
- `validator_secp_pubkey`

The agent uses only `KEYSTORE_PASSWORD` for keystore recovery. If the variable is not already present in the process environment, it reads it from `/home/monad/.env`.

If `AGENT_SAVE_LOGS=true`, the telemetry layer also persists each run to `<runtime_dir>/logs/<unix_timestamp>.log`.

## Run flow

Each process launch is one reconciliation pass, not a blind write.

1. Load `agent.env` and bootstrap state.
2. Discover missing identity fields and persist them back to bootstrap state.
3. Recover the validator secp key from the keystore.
4. Validate the staking mapping for the current tuple.
5. Read the current `monad-rpc` version.
6. Query the registry for tuple existence, latest version, and next nonce.
7. Pick one branch:
   - no tuple on-chain: submit `attestFirst`
   - tuple exists and version matches: update local state only
   - tuple exists and version differs: submit `attestUpdate`
8. Exit after logging the final outcome for the run.

## Retry and replay rules

The send path is designed to survive restarts and partial failures.

- `attested_at_unix` is set when a version is first observed and stays stable while that version is still pending.
- `deadline_unix` is recomputed for every send attempt.
- The signature digest is bound to the validator, contract address, chain ID, nonce, deadline, tag hash, and commit hash.
- If the first submit fails, the agent re-reads on-chain state before retrying.
- If the registry already contains the target version, the retry path stops and local state is reconciled instead of resubmitting.
- If the preserved `attested_at_unix` is no longer strictly greater than the latest on-chain timestamp, the agent logs a warning and exits without forcing a stale resend.

## Logging model

The binary logs every major decision point in the reconciliation:

- config and path resolution
- identity validation
- local version read
- initial on-chain tuple state
- payload reuse vs new payload creation
- first submit, safe retry, and reconciliation after retry
- final run outcome (`noop`, `submitted`, `reconciled`, or `warning-exit`)

Logs are emitted to the process output stream and are intended to be captured by the caller that launches the binary. When `AGENT_SAVE_LOGS=true` is set, the same logs are also written to a per-run file under `<runtime_dir>/logs/`.

## State files

The agent writes three JSON files plus optional per-run log files:

- bootstrap state: `/home/monad/.monad-version-agent/bootstrap-state.json`
- technical state: `<runtime_dir>/agent-state.json`
- mock chain state: `<runtime_dir>/mock-chain-state.json` in `mock` mode
- optional persistent logs: `<runtime_dir>/logs/<unix_timestamp>.log`

Writes are atomic (`temp file + rename`).

Technical state keeps sync metadata such as:

- last observed version
- last confirmed on-chain version
- last tx hashes
- last successful sync time
- pending version tuple (`tag`, `commit`, `attested_at_unix`)

Private keys are never written to these files.
