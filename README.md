# Validator Version Agent

Validator Version Agent is a Rust one-shot binary that reads release policy from `update-policy.json`, freezes release records into a local immutable queue, and publishes versions on-chain in strict queue order.

## Current Status

The Release Code Framework runtime is implemented.

- Policy source: local installer policy file (`update-policy.json`)
- Policy engine with color-code + `policy_mode` + `ttl_hours` + cap (`240`)
- Local disk queue with immutable release records
- Integrity checks before release (`payload_hash`, signature validity, signer identity)
- Strict sequential queue processing (head-only)
- Safe dequeue only after on-chain confirmation via `getLatestVersion`
- No in-process waiting loops; if head is not releasable yet, the run exits

## Version Mapping Contract

The on-chain payload mapping remains:

- `version_raw = release_tag`
- `version_hash = release_hash`
- `timestamp = detected_at (= policy.updated_at)`

## Configuration

Copy `.env.example` to `/home/monad/.monad-version-agent/agent.env` and set required values.

Manual required variables in `agent.env`:

- `TX_SENDER_PRIVATE_KEY`
- `REGISTRY_CONTRACT_ADDRESS`

Runtime/default settings are loaded from:

- `/home/monad/.monad-version-agent/bootstrap-state.json`

Bootstrap location can be overridden with `AGENT_BOOTSTRAP_STATE_PATH`.

The bootstrap state defines `runtime_dir`. By default it is `/home/monad/.monad-version-agent`, and the agent derives these paths unless explicitly overridden:

- `update_policy_path` -> `<runtime_dir>/update-policy.json`
- `release_queue_path` -> `<runtime_dir>/release-queue.json`
- problematic queue snapshot -> `<runtime_dir>/release-queue-problematic.json`
- `registry_abi_path` -> `<runtime_dir>/version-registry.abi.json`
- `mock_chain_state_path` -> `<runtime_dir>/mock-chain-state.json`
- logs -> `<runtime_dir>/logs/<unix_timestamp>.log`

The bootstrap state also controls:

- `policy_source` (`installer`)
- `release_ttl_cap_hours` (`240` by default)
- `attestation_deadline_window_secs`

The keystore password is read from `KEYSTORE_PASSWORD`. By default the agent reads that value from `/home/monad/.env`.

Optional runtime flag:

- `AGENT_SAVE_LOGS=true` writes each run to `<runtime_dir>/logs/<unix_timestamp>.log`

If `chain_gateway_mode=rpc` in bootstrap state, method names can be overridden with:

- `registry_method_is_attested`
- `registry_method_latest_version`
- `registry_method_next_nonce`
- `registry_method_attest_first`
- `registry_method_attest_update`

## Run

Run one full processing pass:

```bash
cargo run
```

Each launch performs exactly one pass:

1. Load config and identity
2. Read `update-policy.json`
3. Enqueue only if `updated_at` is strictly increasing vs queue tail
4. Process queue strictly from head (with integrity self-heal/quarantine rules)
5. Dequeue only after `getLatestVersion` confirms the exact version
6. Exit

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

Logs are emitted to process output via `tracing`. If `AGENT_SAVE_LOGS=true`, logs are also written to `<runtime_dir>/logs/<unix_timestamp>.log`.
