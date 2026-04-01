# Architecture

`validator-version-agent` is a one-shot release processing binary.

The binary reads installer policy from `update-policy.json`, freezes release data into a local queue, and publishes to `VersionRegistry` in strict FIFO order with integrity checks.

## Core Components

- `validator-version-agent` (Rust binary): runtime orchestration, queue processing, signing, and submit/reconcile logic.
- `VersionRegistry` (Solidity): on-chain tuple state, nonce enforcement, deadline checks, staking-based signer verification.
- Staking precompile (`0x0000000000000000000000000000000000001000`): source of truth for validator secp identity.

## Identity Model

Canonical validator identity tuple:

- `validator_id`
- `validator_secp_pubkey`

Flow:

1. Recover secp pubkey from `id-secp` using `monad-keystore recover`.
2. Validate `validator_id <-> secp_pubkey` via staking precompile.
3. Use recovered key for payload signing.

## Policy Source

Current source mode:

- `policy_source = installer`

Current file:

- `/home/monad/.monad-version-agent/update-policy.json`

Fields used by runtime:

- `release_tag`
- `release_hash`
- `color_code` (`green | orange | red | red_silent`)
- `policy_mode` (`immediate | hold`)
- `ttl_hours`
- `updated_at`

`updated_at` is treated as canonical `detected_at`.

## TTL Policy Engine

Rules:

- `green` => immediate (`ttl=0`)
- `orange` => default `24h`, only when `policy_mode=hold`
- `red` => default `48h`, only when `policy_mode=hold`
- `red_silent` => default `72h`, always hold
- `ttl_hours` below default is ignored (default floor)
- `ttl_hours` above default is applied (override up)
- final TTL is capped by `release_ttl_cap_hours` (default `240`)

Release eligibility is computed as:

- `release_at_unix = detected_at + effective_ttl_hours * 3600`

## Queue Model

Queue file:

- `<runtime_dir>/release-queue.json`
- `<runtime_dir>/release-queue-problematic.json` (integrity quarantine log)

Each entry stores:

- `payload` (`detected_at`, `release_tag`, `release_hash`)
- `payload_hash`
- `signature`
- `metadata` (policy snapshot, effective ttl, release time, cap)
- `status`

### Enqueue Rule

On each run:

- read policy
- enqueue only if `policy.updated_at > queue.tail.updated_at`
- if not increasing, skip enqueue and continue queue processing

### Sequential Processing Rule

Processing is always head-only:

1. Verify queue-head integrity (`hash(payload)`, signature validity, signer identity).
2. If `payload_hash` mismatches and `policy.updated_at == head.payload.detected_at`, rebuild head from `update-policy.json`, replace corrupted head, and restart the loop.
3. If `payload_hash` mismatches and `policy.updated_at != head.payload.detected_at`, store the corrupted head in `release-queue-problematic.json` (with `secp_pub_key`), dequeue it, and continue the loop.
4. Compare queue head with on-chain `getLatestVersion`.
5. If already on-chain, dequeue safely.
6. If not on-chain and `now < release_at_unix`, exit run immediately (no wait loop).
7. If releasable:
   - submit with safe retry path
   - re-check on-chain `getLatestVersion`
   - dequeue only on exact confirmation
8. Continue until queue empty or next head is not yet releasable.

## Submit and Retry

For releasable entries:

- action is `attestFirst` or `attestUpdate` from tuple state
- digest binds: validator tuple, contract address, chain id, nonce, deadline, tag hash, commit hash, timestamp
- on first failure, refresh nonce/state and retry once
- if target appears on-chain during retry path, reconcile without duplicate submit

## Safety Properties

- Local freeze prevents silent payload mutation before release.
- Integrity verification prevents tampered queue records from being submitted.
- Non-recoverable payload-hash mismatches are quarantined and removed from active FIFO flow.
- FIFO head-only processing prevents out-of-order publication.
- Safe dequeue only after on-chain confirmation protects against partial success and RPC ambiguity.
- One-shot execution with no internal waits ensures predictable process lifecycle.
