# Changelog

All notable changes to this project are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and the project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.4.0] - 2026-03-31
### Added
- Problematic queue archive file `<runtime_dir>/release-queue-problematic.json` (derived from the active release queue path).
- Quarantine snapshot schema for problematic queue heads: `payload`, `payload_hash`, `signature`, `metadata`, `status`, `secp_pub_key`, and `integrity_error`.

### Changed
- For `payload_hash` mismatches with non-matching `policy.updated_at` vs queue-head `detected_at`, the agent now archives the corrupted head, removes it from the active queue, and continues processing without breaking the run.
- Release-framework tests and operational docs were updated for the quarantine flow.

## [1.3.0] - 2026-03-30
### Added
- Automatic queue-head self-heal when `payload_hash` mismatches and `policy.updated_at == queue_head.detected_at`: the head is rebuilt from `update-policy.json` and reprocessed in the same run.
- Integration coverage for self-heal paths (both immediate submit and wait-exit outcomes).

### Changed
- Queue-head integrity checks now run before wait-policy exit logic, preventing corrupted heads from repeatedly blocking execution until TTL expiration.

## [1.2.0] - 2026-03-30
### Added
- Head-only FIFO release processing loop with safe dequeue via on-chain `getLatestVersion` confirmation and submit/reconcile handling for `attestFirst`/`attestUpdate`.
- Freeze-stage queue snapshots per release record: `payload` (`detected_at`, `release_tag`, `release_hash`), `payload_hash`, `signature`, `metadata`, `status`.
- New release-framework integration tests for enqueue ordering, wait behavior, safe dequeue, and submit flows.

### Changed
- Canonical release timestamping now uses `update-policy.json.updated_at` as `detected_at` across queue and on-chain payload composition.
- Wait-policy evaluation follows the final color/mode rules (`green`, `orange`, `red`, `red_silent`) with default floors, requested TTL override-up behavior, and hard cap enforcement (`cap=240`).
- Runtime execution is consistently one-shot per launch: process one full pass and exit without internal wait loops.

## [1.1.0] - 2026-03-30
### Added
- New policy source based on `update-policy.json` with strict schema parsing/validation and bootstrap-driven path resolution.
- New persistent release queue storage (`release-queue.json`) under runtime directory control.
- Bootstrap/runtime config extensions for policy and queue paths plus TTL cap (`release_ttl_cap_hours`).

### Changed
- Agent workflow was rewritten to the policy+queue framework (replacing the previous startup reconcile/version-source model).
- Release values are sourced from policy (`release_tag`, `release_hash`) instead of runtime command probing.

### Removed
- Legacy `monad-rpc --version` sourcing path.
- Legacy pending-state/startup reconcile implementation.
- Legacy `AGENT_RUN_ONCE=true` logic branch.

## [1.0.0] - 2026-03-17
### Added
- CLI flags `--help` and `--version` for `validator-version-agent`.
- JSON version output with `name`, `version`, `tag`, and `commit`.
- Build-time metadata wiring for `tag`/`commit` via `build.rs` with env override support (`AGENT_BUILD_TAG`, `AGENT_BUILD_COMMIT`) and git fallback.
- CLI integration tests for `--help`, `--version`, and unknown flag behavior.

### Changed
- `VersionRegistry` staking read path now uses a regular external `CALL` (not `STATICCALL`) by removing `view` from the precompile-facing chain, fixing Monad testnet `reverted with data: 0x` on attest calls.

## [0.8.0] - 2026-03-16
### Added
- New regression coverage for staking selector compatibility in Solidity tests, asserting `IMonadStaking.getValidator(uint64)` uses selector `0x2b6d639a`.
- RPC endpoint normalization tests for bootstrap config (`host:port`, `https` without port, `https` with port, and invalid URL rejection).

### Changed
- Bootstrap runtime RPC configuration now uses a single `rpc_endpoint` field (schema version `6`) instead of `rpc_host` + `rpc_port`.
- Runtime RPC resolution is centralized behind one endpoint path (`resolved_rpc_endpoint`) shared by staking identity lookup and the on-chain gateway.
- Contract staking interface/call was updated to `getValidator(uint64)` so on-chain attest flows use the selector supported by Monad precompile (`0x2b6d639a`).
- Bootstrap template and operation docs were updated to document `rpc_endpoint` behavior and scheme normalization.

## [0.7.0] - 2026-03-16
### Added
- Shared resilience layer for blocking operations: bounded retries, exponential backoff with jitter, and explicit external-operation timeouts.
- New Rust↔Solidity signature integration test (`anvil`-backed) that verifies the full path from Rust digest/signature generation to successful `VersionRegistry.attestFirst`.
- Golden digest vector test to lock digest encoding compatibility.

### Changed
- Identity resolution now treats the keystore secp pubkey as the source of truth and self-heals stale `validator_id` values via staking lookup before send paths.
- Keystore recovery paths were split so identity checks use pubkey-only parsing while private key extraction remains limited to signing paths.
- External dependency calls were hardened with timeouts/retries for `monad-keystore recover`, `monad-rpc --version`, and staking precompile RPC calls.
- ABI bytes arguments in the Rust RPC gateway now use `ethers::types::Bytes` for contract calls.

## [0.6.0] - 2026-03-15
### Added
- Signed attestation deadlines with configurable `attestation_deadline_window_secs`.
- Persistent pending attestation state for `tag`, `commit`, and `attested_at_unix` so one-shot retries can resume the same version attestation after restart.
- Expanded Rust and Foundry coverage for safe retry flows, deadline expiry, malformed signatures/pubkeys, and monotonic timestamp enforcement.
- Explicit run outcome logging for `noop`, `submitted`, `reconciled`, and `warning-exit` paths.
- Optional per-run log file persistence behind `AGENT_SAVE_LOGS=true`, writing logs under `<runtime_dir>/logs/` from bootstrap state.
- `runtime_dir` in bootstrap state, with default sample value `/home/monad/.monad-version-agent`.

### Changed
- `VersionRegistry` signatures now include `deadline_unix`, and `attestUpdate` only accepts timestamps that move forward.
- The agent retry flow now refreshes `deadline_unix` while preserving `attested_at_unix` for the same pending version, and rejects resend when that preserved timestamp is no longer greater than the latest on-chain timestamp.
- The runtime is now one-shot only: each launch performs a single reconciliation pass and exits.
- Bootstrap config, ABI export, and docs were synchronized with the new attestation deadline, retry semantics, and one-shot execution model.
- The bootstrap state now owns `runtime_dir`, and default ABI/state/mock/log paths are derived from it instead of being hardcoded separately.
- The telemetry layer now resolves its persistent log directory from bootstrap state instead of from a hardcoded path, and creates `<runtime_dir>/logs/` automatically when needed.

### Removed
- Mutable staking source configuration from `VersionRegistry`; the contract now uses the canonical staking precompile as an immutable dependency.
- The obsolete Foundry script for updating the staking source after deployment.
- Internal monitor loop and bundled `systemd` service example.

## [0.5.0] - 2026-03-14
### Changed
- Switched to a bootstrap-first runtime configuration model.
- Reduced `.env` to manual required inputs only (`TX_SENDER_PRIVATE_KEY`, `REGISTRY_CONTRACT_ADDRESS`).
- Moved non-manual runtime settings (RPC, paths, gateway mode, ABI/method settings, intervals) to `bootstrap/agent-bootstrap-state.json`.

### Added
- First-start identity discovery and persistence:
  - `chain_id` from `node.toml`
  - `validator_secp_pubkey` from keystore recover
  - `validator_id` from staking lookup by secp pubkey

## [0.4.0] - 2026-03-13
### Added
- Foundry deployment/broadcast scripts for `VersionRegistry`:
  - deploy
  - set staking source
  - transfer ownership (step 1)
  - accept ownership (step 2)
- Deployment runbook for script usage and required environment variables.

## [0.3.0] - 2026-03-13
### Added
- `VersionRegistry` Solidity contract with staking-backed signer validation.
- On-chain compressed secp256k1 pubkey to EVM address derivation.
- Per-identity nonce replay protection and separated `attestFirst`/`attestUpdate` flows.
- Two-step ownership transfer and staking contract address management.
- Foundry contract test suite and synchronized ABI export for Rust RPC gateway.

## [0.2.0] - 2026-03-13
### Added
- Real EVM RPC chain gateway (`ethers`) with ABI-based reads/writes and confirmation handling.
- Digest signing flow wired into startup and runtime submit paths.
- Configurable contract method names for ABI compatibility.

### Changed
- Local technical state now stores sync/update metadata only.
- Identity settings were moved to configuration and validated against keystore + staking before any send path.

## [0.1.0] - 2026-03-13
### Added
- Initial Rust binary architecture (`config`, `version`, `state`, `keystore`, `staking`, `chain`, `monitor`, `app`).
- `monad-rpc --version` parsing with strict mapping (`version_raw=tag`, `version_hash=commit`).
- Keystore integration and staking precompile lookup logic.
- Cold-start reconciliation and monitor loop with identity-gated transaction flow.
- Mock chain gateway for deterministic local startup/runtime testing.
- Unit and integration tests for core parsing, identity validation, and startup branches.
