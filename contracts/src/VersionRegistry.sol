// SPDX-License-Identifier: MIT
pragma solidity 0.8.24;

interface IMonadStaking {
    function getValidator(uint64 validatorId)
        external
        returns (
            address authAddress,
            uint256 flags,
            uint256 executionStake,
            uint256 accumulatedRewardsPerToken,
            uint256 executionCommission,
            uint256 unclaimedRewards,
            uint256 consensusStake,
            uint256 consensusCommission,
            uint256 snapshotStake,
            uint256 snapshotCommission,
            bytes memory secpPubKey,
            bytes memory blsPubKey
        );
}

library SignatureVerifier {
    uint256 internal constant SECP256K1N_HALF = 0x7fffffffffffffffffffffffffffffff5d576e7357a4501ddfe92f46681b20a0;

    error InvalidSignatureLength(uint256 length);
    error InvalidSignatureV(uint8 v);
    error InvalidSignatureS(bytes32 s);
    error InvalidSignature();

    function recover(bytes32 digest, bytes calldata signature) internal pure returns (address signer) {
        if (signature.length != 65) {
            revert InvalidSignatureLength(signature.length);
        }

        bytes32 r;
        bytes32 s;
        uint8 v;
        assembly {
            r := calldataload(signature.offset)
            s := calldataload(add(signature.offset, 0x20))
            v := byte(0, calldataload(add(signature.offset, 0x40)))
        }

        if (v < 27) {
            v += 27;
        }
        if (v != 27 && v != 28) {
            revert InvalidSignatureV(v);
        }
        if (uint256(s) > SECP256K1N_HALF) {
            revert InvalidSignatureS(s);
        }

        signer = ecrecover(digest, v, r, s);
        if (signer == address(0)) {
            revert InvalidSignature();
        }
    }
}

library Secp256k1 {
    uint256 internal constant P = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEFFFFFC2F;
    uint256 internal constant SQRT_EXPONENT = 0x3FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFBFFFFF0C;

    error InvalidCompressedKeyLength(uint256 length);
    error InvalidCompressedKeyPrefix(uint8 prefix);
    error InvalidCompressedKeyX(uint256 x);
    error InvalidCompressedPoint();
    error ModExpFailed();

    function compressedPubKeyToAddress(bytes memory compressedPubKey) internal view returns (address) {
        if (compressedPubKey.length != 33) {
            revert InvalidCompressedKeyLength(compressedPubKey.length);
        }

        uint8 prefix = uint8(compressedPubKey[0]);
        if (prefix != 0x02 && prefix != 0x03) {
            revert InvalidCompressedKeyPrefix(prefix);
        }

        uint256 x;
        assembly {
            x := mload(add(compressedPubKey, 0x21))
        }
        if (x >= P) {
            revert InvalidCompressedKeyX(x);
        }

        // y^2 = x^3 + 7 (mod p)
        uint256 ySquared = addmod(mulmod(mulmod(x, x, P), x, P), 7, P);
        uint256 y = _modExp(ySquared, SQRT_EXPONENT, P);

        if (mulmod(y, y, P) != ySquared) {
            revert InvalidCompressedPoint();
        }

        bool shouldBeOdd = prefix == 0x03;
        bool isOdd = (y & 1) == 1;
        if (isOdd != shouldBeOdd) {
            y = P - y;
        }

        bytes32 pubkeyHash = keccak256(abi.encodePacked(x, y));
        return address(uint160(uint256(pubkeyHash)));
    }

    function _modExp(uint256 base, uint256 exponent, uint256 modulus) private view returns (uint256 result) {
        bytes memory input = abi.encode(uint256(32), uint256(32), uint256(32), base, exponent, modulus);
        bytes memory output = new bytes(32);

        bool success;
        assembly {
            success := staticcall(gas(), 0x05, add(input, 0x20), mload(input), add(output, 0x20), 0x20)
        }
        if (!success) {
            revert ModExpFailed();
        }

        result = abi.decode(output, (uint256));
    }
}

abstract contract Ownable2StepLite {
    address private _owner;
    address private _pendingOwner;

    error NotOwner(address caller);
    error NotPendingOwner(address caller);
    error ZeroAddressOwner();

    event OwnershipTransferStarted(address indexed previousOwner, address indexed pendingOwner);
    event OwnershipTransferred(address indexed previousOwner, address indexed newOwner);

    constructor(address initialOwner) {
        if (initialOwner == address(0)) {
            revert ZeroAddressOwner();
        }
        _owner = initialOwner;
        emit OwnershipTransferred(address(0), initialOwner);
    }

    modifier onlyOwner() {
        if (msg.sender != _owner) {
            revert NotOwner(msg.sender);
        }
        _;
    }

    function owner() public view returns (address) {
        return _owner;
    }

    function pendingOwner() public view returns (address) {
        return _pendingOwner;
    }

    function transferOwnership(address newOwner) external onlyOwner {
        if (newOwner == address(0)) {
            revert ZeroAddressOwner();
        }

        _pendingOwner = newOwner;
        emit OwnershipTransferStarted(_owner, newOwner);
    }

    function acceptOwnership() external {
        if (msg.sender != _pendingOwner) {
            revert NotPendingOwner(msg.sender);
        }

        address previousOwner = _owner;
        _owner = msg.sender;
        _pendingOwner = address(0);

        emit OwnershipTransferred(previousOwner, msg.sender);
    }
}

contract VersionRegistry is Ownable2StepLite {
    address public constant DEFAULT_STAKING_PRECOMPILE = 0x0000000000000000000000000000000000001000;

    struct VersionRecord {
        bool exists;
        uint64 timestamp;
        string versionRaw;
        string versionHash;
    }

    mapping(bytes32 tupleHash => VersionRecord record) private _records;
    mapping(bytes32 tupleHash => uint64 nonce) private _nextNonce;

    address public immutable stakingContract;

    error ValidatorNotFound(uint64 validatorId);
    error StakingPubKeyMismatch();
    error InvalidNonce(uint64 expected, uint64 provided);
    error InvalidSigner(address recovered, address expected);
    error TupleAlreadyInitialized(bytes32 tupleHash);
    error TupleNotInitialized(bytes32 tupleHash);
    error ExpiredDeadline(uint64 deadline, uint64 currentTimestamp);
    error NonIncreasingTimestamp(uint64 previousTimestamp, uint64 providedTimestamp);

    event VersionAttested(
        uint64 indexed validatorId,
        bytes secpPubKey,
        uint64 timestamp,
        string versionRaw,
        string versionHash,
        uint64 nonce,
        uint64 deadline,
        bool isFirst
    );

    constructor(address initialOwner) Ownable2StepLite(initialOwner) {
        stakingContract = DEFAULT_STAKING_PRECOMPILE;
    }

    function hasAttestFirst(uint64 validatorId, bytes calldata secpPubKey) external view returns (bool) {
        return _records[_tupleKey(validatorId, secpPubKey)].exists;
    }

    function getLatestVersion(uint64 validatorId, bytes calldata secpPubKey)
        external
        view
        returns (uint64 timestamp, string memory versionRaw, string memory versionHash)
    {
        bytes32 tupleHash = _tupleKey(validatorId, secpPubKey);
        VersionRecord storage record = _records[tupleHash];
        if (!record.exists) {
            revert TupleNotInitialized(tupleHash);
        }

        return (record.timestamp, record.versionRaw, record.versionHash);
    }

    function getNextNonce(uint64 validatorId, bytes calldata secpPubKey) external view returns (uint64) {
        return _nextNonce[_tupleKey(validatorId, secpPubKey)];
    }

    function buildDigest(
        uint64 validatorId,
        uint64 timestamp,
        string calldata versionRaw,
        string calldata versionHash,
        uint64 nonce,
        uint64 deadline
    ) external view returns (bytes32) {
        return _buildDigest(
            validatorId, timestamp, keccak256(bytes(versionRaw)), keccak256(bytes(versionHash)), nonce, deadline
        );
    }

    function attestFirst(
        uint64 validatorId,
        bytes calldata secpPubKey,
        uint64 timestamp,
        string calldata versionRaw,
        string calldata versionHash,
        uint64 nonce,
        uint64 deadline,
        bytes calldata signature
    ) external {
        bytes32 tupleHash = _tupleKey(validatorId, secpPubKey);
        if (_records[tupleHash].exists) {
            revert TupleAlreadyInitialized(tupleHash);
        }

        _attest(validatorId, secpPubKey, timestamp, versionRaw, versionHash, nonce, deadline, signature);
        emit VersionAttested(validatorId, secpPubKey, timestamp, versionRaw, versionHash, nonce, deadline, true);
    }

    function attestUpdate(
        uint64 validatorId,
        bytes calldata secpPubKey,
        uint64 timestamp,
        string calldata versionRaw,
        string calldata versionHash,
        uint64 nonce,
        uint64 deadline,
        bytes calldata signature
    ) external {
        bytes32 tupleHash = _tupleKey(validatorId, secpPubKey);
        if (!_records[tupleHash].exists) {
            revert TupleNotInitialized(tupleHash);
        }
        uint64 previousTimestamp = _records[tupleHash].timestamp;
        if (timestamp <= previousTimestamp) {
            revert NonIncreasingTimestamp(previousTimestamp, timestamp);
        }

        _attest(validatorId, secpPubKey, timestamp, versionRaw, versionHash, nonce, deadline, signature);
        emit VersionAttested(validatorId, secpPubKey, timestamp, versionRaw, versionHash, nonce, deadline, false);
    }

    function _attest(
        uint64 validatorId,
        bytes calldata secpPubKey,
        uint64 timestamp,
        string calldata versionRaw,
        string calldata versionHash,
        uint64 nonce,
        uint64 deadline,
        bytes calldata signature
    ) private {
        bytes32 tupleHash = _tupleKey(validatorId, secpPubKey);
        uint64 expectedNonce = _nextNonce[tupleHash];
        if (nonce != expectedNonce) {
            revert InvalidNonce(expectedNonce, nonce);
        }

        uint64 currentTimestamp = uint64(block.timestamp);
        if (currentTimestamp > deadline) {
            revert ExpiredDeadline(deadline, currentTimestamp);
        }

        _validateSignature(validatorId, secpPubKey, timestamp, versionRaw, versionHash, nonce, deadline, signature);

        _records[tupleHash] =
            VersionRecord({exists: true, timestamp: timestamp, versionRaw: versionRaw, versionHash: versionHash});

        _nextNonce[tupleHash] = expectedNonce + 1;
    }

    function _validateSignature(
        uint64 validatorId,
        bytes calldata secpPubKey,
        uint64 timestamp,
        string calldata versionRaw,
        string calldata versionHash,
        uint64 nonce,
        uint64 deadline,
        bytes calldata signature
    ) private {
        bytes memory stakingSecpPubKey = _readValidatorSecpPubKey(validatorId);
        if (keccak256(stakingSecpPubKey) != keccak256(secpPubKey)) {
            revert StakingPubKeyMismatch();
        }

        address expectedSigner = Secp256k1.compressedPubKeyToAddress(stakingSecpPubKey);
        bytes32 digest = _buildDigest(
            validatorId, timestamp, keccak256(bytes(versionRaw)), keccak256(bytes(versionHash)), nonce, deadline
        );
        address signer = SignatureVerifier.recover(digest, signature);
        if (signer != expectedSigner) {
            revert InvalidSigner(signer, expectedSigner);
        }
    }

    function _tupleKey(uint64 validatorId, bytes calldata secpPubKey) private pure returns (bytes32) {
        return keccak256(abi.encode(validatorId, secpPubKey));
    }

    function _buildDigest(
        uint64 validatorId,
        uint64 timestamp,
        bytes32 versionRawHash,
        bytes32 versionHashHash,
        uint64 nonce,
        uint64 deadline
    ) private view returns (bytes32) {
        return keccak256(
            abi.encode(
                uint256(timestamp),
                uint256(validatorId),
                address(this),
                block.chainid,
                uint256(nonce),
                uint256(deadline),
                versionRawHash,
                versionHashHash
            )
        );
    }

    function _readValidatorSecpPubKey(uint64 validatorId) private returns (bytes memory secpPubKey) {
        (,,,,,,,,,, secpPubKey,) = IMonadStaking(stakingContract).getValidator(validatorId);

        if (secpPubKey.length == 0 || _allBytesZero(secpPubKey)) {
            revert ValidatorNotFound(validatorId);
        }
    }

    function _allBytesZero(bytes memory data) private pure returns (bool) {
        for (uint256 i = 0; i < data.length; i++) {
            if (data[i] != 0x00) {
                return false;
            }
        }
        return true;
    }
}
