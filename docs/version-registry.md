# Version Registry

`VersionRegistry` is the on-chain store for validator version attestations.

Source files:

- `contracts/src/VersionRegistry.sol`
- `contracts/version-registry.abi.json`

For agent `rpc` mode, copy the ABI to `<runtime_dir>/version-registry.abi.json` by default, or point `registry_abi_path` at a different readable location in bootstrap state.

## What the contract guarantees

Each record is keyed by:

- `validatorId`
- `secpPubKey`

For every write, the contract enforces:

- the tuple exists in staking
- the submitted `secpPubKey` matches staking data for `validatorId`
- the signature was produced by the validator secp key
- the tuple nonce matches the expected next nonce
- the signed deadline has not expired
- `attestUpdate` uses a strictly increasing timestamp

The contract stores the latest accepted record for the tuple:

- `timestamp`
- `versionRaw`
- `versionHash`

## Validation model

The staking source is fixed at deployment time:

```text
0x0000000000000000000000000000000000001000
```

The contract reads staking data through `getValidator(uint64)` (selector `0x2b6d639a`) and treats that response as the source of truth for validator secp identity.

### Attestation pipeline

`attestFirst` and `attestUpdate` share the same core pipeline, with additional prechecks:

1. Tuple state precheck:
   - `attestFirst` rejects existing tuples (`TupleAlreadyInitialized`).
   - `attestUpdate` requires existing tuples (`TupleNotInitialized`) and requires `timestamp` to be strictly increasing (`NonIncreasingTimestamp`).
2. Nonce check:
   - compares provided `nonce` with tuple `nextNonce` (`InvalidNonce` on mismatch).
3. Deadline check:
   - rejects if `block.timestamp > deadline` (`ExpiredDeadline`).
4. Staking identity check:
   - reads `secpPubKey` for `validatorId` from staking;
   - rejects missing/zero staking key (`ValidatorNotFound`);
   - rejects if submitted `secpPubKey` differs from staking key (`StakingPubKeyMismatch`).
5. Signer derivation:
   - derives expected EVM address from staking compressed secp256k1 pubkey.
6. Digest reconstruction:
   - rebuilds digest from `timestamp`, `validatorId`, `address(this)`, `block.chainid`, `nonce`, `deadline`, `keccak(versionRaw)`, `keccak(versionHash)`.
7. Signature validation and recovery:
   - expects `signature` length 65 bytes (`r || s || v`);
   - normalizes `v` (`0/1` -> `27/28`), rejects other values;
   - enforces low-`s` malleability bound;
   - runs `ecrecover` and rejects zero address;
   - rejects if recovered signer != expected signer (`InvalidSigner`).
8. State write:
   - stores `(timestamp, versionRaw, versionHash)`;
   - increments tuple nonce.

### Security properties

- The gas-paying sender is not used as validator authority. Any account can submit the transaction, but only a valid validator signature passes.
- Replay protection is tuple-scoped via nonce and bounded by deadline.
- Signature domain separation includes contract address and chain ID, preventing cross-contract and cross-network replay.
- Validator identity authority remains on staking precompile, not off-chain configuration.

## Digest format

The digest is:

```solidity
keccak256(
    abi.encode(
        uint256(timestamp),
        uint256(validatorId),
        address(this),
        block.chainid,
        uint256(nonce),
        uint256(deadline),
        keccak256(bytes(versionRaw)),
        keccak256(bytes(versionHash))
    )
)
```

This matches the Rust builder in `src/chain/tx_builder.rs`.

## Public interface

Read methods:

- `hasAttestFirst(uint64 validatorId, bytes secpPubKey) -> bool`
- `getLatestVersion(uint64 validatorId, bytes secpPubKey) -> (uint64 timestamp, string versionRaw, string versionHash)`
- `getNextNonce(uint64 validatorId, bytes secpPubKey) -> uint64`
- `buildDigest(uint64 validatorId, uint64 timestamp, string versionRaw, string versionHash, uint64 nonce, uint64 deadline) -> bytes32`

Write methods:

- `attestFirst(uint64, bytes, uint64, string, string, uint64, uint64, bytes)`
- `attestUpdate(uint64, bytes, uint64, string, string, uint64, uint64, bytes)`

Ownership methods:

- `transferOwnership(address)`
- `acceptOwnership()`

Events:

- `VersionAttested(uint64 validatorId, bytes secpPubKey, uint64 timestamp, string versionRaw, string versionHash, uint64 nonce, uint64 deadline, bool isFirst)`

## Deployment

Scripts:

- `contracts/script/DeployVersionRegistry.s.sol`
- `contracts/script/TransferVersionRegistryOwnership.s.sol`
- `contracts/script/AcceptVersionRegistryOwnership.s.sol`

Set the RPC URL:

```bash
export MONAD_RPC_URL="http://127.0.0.1:8080"
```

Deploy:

```bash
export DEPLOYER_PRIVATE_KEY="0x..."
# Optional:
# export VERSION_REGISTRY_OWNER="0x..."

forge script contracts/script/DeployVersionRegistry.s.sol:DeployVersionRegistryScript \
  --rpc-url "$MONAD_RPC_URL" \
  --broadcast
```

The staking precompile address is immutable. There is no post-deploy admin hook to swap it out.

## Ownership transfer

Start the transfer from the current owner:

```bash
export OWNER_PRIVATE_KEY="0x..."
export VERSION_REGISTRY_ADDRESS="0x..."
export NEW_OWNER_ADDRESS="0x..."

forge script contracts/script/TransferVersionRegistryOwnership.s.sol:TransferVersionRegistryOwnershipScript \
  --rpc-url "$MONAD_RPC_URL" \
  --broadcast
```

Accept from the pending owner:

```bash
export PENDING_OWNER_PRIVATE_KEY="0x..."
export VERSION_REGISTRY_ADDRESS="0x..."

forge script contracts/script/AcceptVersionRegistryOwnership.s.sol:AcceptVersionRegistryOwnershipScript \
  --rpc-url "$MONAD_RPC_URL" \
  --broadcast
```

Drop `--broadcast` for a dry run.

## Testing

Contract tests live in `contracts/test/VersionRegistry.t.sol`.

Run them with:

```bash
FOUNDRY_OFFLINE=true forge test
```
