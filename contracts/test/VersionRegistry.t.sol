// SPDX-License-Identifier: MIT
pragma solidity 0.8.24;

import {
    IMonadStaking,
    Ownable2StepLite,
    Secp256k1,
    SignatureVerifier,
    VersionRegistry
} from "../src/VersionRegistry.sol";

interface Vm {
    function sign(uint256 privateKey, bytes32 digest) external returns (uint8 v, bytes32 r, bytes32 s);
    function addr(uint256 privateKey) external returns (address);
    function expectRevert(bytes4 selector) external;
    function expectRevert(bytes calldata data) external;
    function prank(address msgSender) external;
    function etch(address target, bytes calldata runtimeBytecode) external;
    function warp(uint256 newTimestamp) external;
}

contract MockMonadStaking is IMonadStaking {
    mapping(uint64 validatorId => bytes secpPubKey) private _validatorSecp;

    function setValidatorSecp(uint64 validatorId, bytes calldata secpPubKey) external {
        _validatorSecp[validatorId] = secpPubKey;
    }

    function getValidator(uint64 validatorId)
        external
        view
        returns (
            address,
            uint256,
            uint256,
            uint256,
            uint256,
            uint256,
            uint256,
            uint256,
            uint256,
            uint256,
            bytes memory secpPubKey,
            bytes memory blsPubKey
        )
    {
        secpPubKey = _validatorSecp[validatorId];
        blsPubKey = bytes("");
        return (address(0), 0, 0, 0, 0, 0, 0, 0, 0, 0, secpPubKey, blsPubKey);
    }
}

contract VersionRegistryTest {
    address private constant VM_ADDRESS = address(uint160(uint256(keccak256("hevm cheat code"))));
    address private constant STAKING_ADDRESS = 0x0000000000000000000000000000000000001000;

    Vm private constant vm = Vm(VM_ADDRESS);

    uint256 private constant VALIDATOR_PRIVATE_KEY = 0x4c0883a69102937d6231471b5dbb6204fe5129617082798f7e5f2fa0b4e86f49;
    uint256 private constant ATTACKER_PRIVATE_KEY = 0x59c6995e998f97a5a0044966f0945383f2f6f6f6f6f6f6f6f6f6f6f6f6f6f6f6;
    uint256 private constant SECP256K1N_HALF = 0x7fffffffffffffffffffffffffffffff5d576e7357a4501ddfe92f46681b20a0;
    bytes32 private constant SECP256K1_P = 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEFFFFFC2F;

    uint64 private constant VALIDATOR_ID = 73;
    uint64 private constant BASE_TIMESTAMP = 1_736_000_000;
    uint64 private constant DEFAULT_DEADLINE_WINDOW = 300;

    bytes32 private constant VALIDATOR_X = 0x10c19d38e266e3b5a4bed8a6a90d27029982dada35d02324f8e66f0fc68adfe2;

    MockMonadStaking private staking;
    VersionRegistry private registry;

    function setUp() public {
        MockMonadStaking implementation = new MockMonadStaking();
        vm.etch(STAKING_ADDRESS, address(implementation).code);
        staking = MockMonadStaking(STAKING_ADDRESS);
        registry = new VersionRegistry(address(this));
        vm.warp(1_800_000_000);
    }

    function test_constructor_setsImmutableStakingContract() public view {
        _assertEqAddress(registry.stakingContract(), STAKING_ADDRESS, "unexpected immutable staking address");
    }

    function test_stakingSelector_matchesMonadPrecompile() public pure {
        require(
            IMonadStaking.getValidator.selector == bytes4(0x2b6d639a),
            "unexpected getValidator selector"
        );
    }

    function test_buildDigest_changesWhenDeadlineChanges() public view {
        bytes32 first = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline());
        bytes32 second =
            registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline() + 1);

        require(first != second, "deadline must influence digest");
    }

    function test_attestFirst_storesInitialVersionAndNonce() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        uint64 nonce = registry.getNextNonce(VALIDATOR_ID, secpPubKey);
        _assertEqU64(nonce, 0, "expected initial nonce 0");

        string memory versionRaw = "v0.13.0";
        string memory versionHash = "0a9cbb8227207a7b33ddf5caf7bd796e855df99f";
        uint64 deadline = _defaultDeadline();

        bytes32 digest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, versionRaw, versionHash, nonce, deadline);
        bytes memory signature = _signDigest(VALIDATOR_PRIVATE_KEY, digest);

        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, versionRaw, versionHash, nonce, deadline, signature
        );

        bool isAttested = registry.hasAttestFirst(VALIDATOR_ID, secpPubKey);
        _assertTrue(isAttested, "expected tuple to be initialized");

        (uint64 onchainTimestamp, string memory onchainVersionRaw, string memory onchainVersionHash) =
            registry.getLatestVersion(VALIDATOR_ID, secpPubKey);

        _assertEqU64(onchainTimestamp, BASE_TIMESTAMP, "unexpected on-chain timestamp");
        _assertEqString(onchainVersionRaw, versionRaw, "unexpected on-chain versionRaw");
        _assertEqString(onchainVersionHash, versionHash, "unexpected on-chain versionHash");

        uint64 nextNonce = registry.getNextNonce(VALIDATOR_ID, secpPubKey);
        _assertEqU64(nextNonce, 1, "expected nonce increment after attestFirst");
    }

    function test_attestFirst_revertsWhenValidatorMissingInStaking() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        uint64 deadline = _defaultDeadline();

        bytes32 digest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash", 0, deadline);
        bytes memory signature = _signDigest(VALIDATOR_PRIVATE_KEY, digest);

        vm.expectRevert(abi.encodeWithSelector(VersionRegistry.ValidatorNotFound.selector, VALIDATOR_ID));
        registry.attestFirst(VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, deadline, signature);
    }

    function test_attestFirst_revertsWhenValidatorPubkeyIsAllZeroBytes() public {
        bytes memory zeroPubKey = new bytes(33);
        staking.setValidatorSecp(VALIDATOR_ID, zeroPubKey);

        vm.expectRevert(abi.encodeWithSelector(VersionRegistry.ValidatorNotFound.selector, VALIDATOR_ID));
        registry.attestFirst(VALIDATOR_ID, zeroPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), "");
    }

    function test_attestFirst_revertsWhenDeadlineExpired() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        uint64 expiredDeadline = uint64(block.timestamp - 1);
        bytes32 digest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash", 0, expiredDeadline);
        bytes memory signature = _signDigest(VALIDATOR_PRIVATE_KEY, digest);

        vm.expectRevert(
            abi.encodeWithSelector(VersionRegistry.ExpiredDeadline.selector, expiredDeadline, uint64(block.timestamp))
        );
        registry.attestFirst(VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, expiredDeadline, signature);
    }

    function test_attestFirst_revertsWhenStakingPubkeyDoesNotMatchTuple() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        bytes memory mismatchedStakingKey = abi.encodePacked(bytes1(0x02), VALIDATOR_X);
        staking.setValidatorSecp(VALIDATOR_ID, mismatchedStakingKey);

        bytes32 digest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline());
        bytes memory signature = _signDigest(VALIDATOR_PRIVATE_KEY, digest);

        vm.expectRevert(VersionRegistry.StakingPubKeyMismatch.selector);
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), signature
        );
    }

    function test_attestFirst_revertsWhenSignatureFromUnexpectedSigner() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        uint64 deadline = _defaultDeadline();
        bytes32 digest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash", 0, deadline);
        bytes memory signature = _signDigest(ATTACKER_PRIVATE_KEY, digest);
        address recoveredSigner = vm.addr(ATTACKER_PRIVATE_KEY);
        address expectedSigner = vm.addr(VALIDATOR_PRIVATE_KEY);

        vm.expectRevert(abi.encodeWithSelector(VersionRegistry.InvalidSigner.selector, recoveredSigner, expectedSigner));
        registry.attestFirst(VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, deadline, signature);
    }

    function test_attestFirst_revertsWhenSignatureHasInvalidLength() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        vm.expectRevert(abi.encodeWithSelector(SignatureVerifier.InvalidSignatureLength.selector, 64));
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), new bytes(64)
        );
    }

    function test_attestFirst_revertsWhenSignatureHasInvalidV() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        bytes memory signature = abi.encodePacked(bytes32(uint256(1)), bytes32(uint256(2)), bytes1(uint8(29)));

        vm.expectRevert(abi.encodeWithSelector(SignatureVerifier.InvalidSignatureV.selector, uint8(29)));
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), signature
        );
    }

    function test_attestFirst_revertsWhenSignatureHasHighS() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        bytes32 highS = bytes32(SECP256K1N_HALF + 1);
        bytes memory signature = abi.encodePacked(bytes32(uint256(1)), highS, bytes1(uint8(27)));

        vm.expectRevert(abi.encodeWithSelector(SignatureVerifier.InvalidSignatureS.selector, highS));
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), signature
        );
    }

    function test_attestFirst_revertsWhenSignatureIsInvalid() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        bytes memory signature = abi.encodePacked(bytes32(0), bytes32(0), bytes1(uint8(27)));

        vm.expectRevert(SignatureVerifier.InvalidSignature.selector);
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), signature
        );
    }

    function test_attestFirst_revertsWhenCompressedKeyLengthIsInvalid() public {
        bytes memory malformedPubKey = bytes("short compressed pubkey marker!");
        staking.setValidatorSecp(VALIDATOR_ID, malformedPubKey);

        vm.expectRevert(abi.encodeWithSelector(Secp256k1.InvalidCompressedKeyLength.selector, malformedPubKey.length));
        registry.attestFirst(
            VALIDATOR_ID, malformedPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), ""
        );
    }

    function test_attestFirst_revertsWhenCompressedKeyPrefixIsInvalid() public {
        bytes memory malformedPubKey = abi.encodePacked(bytes1(0x04), VALIDATOR_X);
        staking.setValidatorSecp(VALIDATOR_ID, malformedPubKey);

        vm.expectRevert(abi.encodeWithSelector(Secp256k1.InvalidCompressedKeyPrefix.selector, uint8(0x04)));
        registry.attestFirst(
            VALIDATOR_ID, malformedPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), ""
        );
    }

    function test_attestFirst_revertsWhenCompressedKeyXIsInvalid() public {
        bytes memory malformedPubKey = abi.encodePacked(bytes1(0x02), SECP256K1_P);
        staking.setValidatorSecp(VALIDATOR_ID, malformedPubKey);

        vm.expectRevert(abi.encodeWithSelector(Secp256k1.InvalidCompressedKeyX.selector, uint256(SECP256K1_P)));
        registry.attestFirst(
            VALIDATOR_ID, malformedPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), ""
        );
    }

    function test_attestFirst_revertsWhenCompressedKeyPointIsInvalid() public {
        bytes memory malformedPubKey = abi.encodePacked(bytes1(0x02), bytes32(0));
        staking.setValidatorSecp(VALIDATOR_ID, malformedPubKey);

        vm.expectRevert(Secp256k1.InvalidCompressedPoint.selector);
        registry.attestFirst(
            VALIDATOR_ID, malformedPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, _defaultDeadline(), ""
        );
    }

    function test_attestUpdate_revertsOnInvalidNonceThenSucceeds() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        uint64 firstDeadline = _defaultDeadline();
        bytes32 firstDigest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash-a", 0, firstDeadline);
        bytes memory firstSignature = _signDigest(VALIDATOR_PRIVATE_KEY, firstDigest);
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash-a", 0, firstDeadline, firstSignature
        );

        uint64 updateTimestamp = BASE_TIMESTAMP + 3600;
        uint64 updateDeadline = _defaultDeadline();

        bytes32 wrongNonceDigest =
            registry.buildDigest(VALIDATOR_ID, updateTimestamp, "v0.14.0", "hash-b", 0, updateDeadline);
        bytes memory wrongNonceSignature = _signDigest(VALIDATOR_PRIVATE_KEY, wrongNonceDigest);

        vm.expectRevert(abi.encodeWithSelector(VersionRegistry.InvalidNonce.selector, uint64(1), uint64(0)));
        registry.attestUpdate(
            VALIDATOR_ID, secpPubKey, updateTimestamp, "v0.14.0", "hash-b", 0, updateDeadline, wrongNonceSignature
        );

        bytes32 updateDigest =
            registry.buildDigest(VALIDATOR_ID, updateTimestamp, "v0.14.0", "hash-b", 1, updateDeadline);
        bytes memory updateSignature = _signDigest(VALIDATOR_PRIVATE_KEY, updateDigest);
        registry.attestUpdate(
            VALIDATOR_ID, secpPubKey, updateTimestamp, "v0.14.0", "hash-b", 1, updateDeadline, updateSignature
        );

        (uint64 finalTimestamp, string memory finalVersionRaw, string memory finalVersionHash) =
            registry.getLatestVersion(VALIDATOR_ID, secpPubKey);
        _assertEqU64(finalTimestamp, updateTimestamp, "unexpected updated timestamp");
        _assertEqString(finalVersionRaw, "v0.14.0", "unexpected updated versionRaw");
        _assertEqString(finalVersionHash, "hash-b", "unexpected updated versionHash");

        uint64 nextNonce = registry.getNextNonce(VALIDATOR_ID, secpPubKey);
        _assertEqU64(nextNonce, 2, "expected nonce increment after update");
    }

    function test_attestUpdate_revertsWhenTimestampDoesNotIncrease() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        uint64 firstDeadline = _defaultDeadline();
        bytes32 firstDigest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash-a", 0, firstDeadline);
        bytes memory firstSignature = _signDigest(VALIDATOR_PRIVATE_KEY, firstDigest);
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash-a", 0, firstDeadline, firstSignature
        );

        uint64 updateDeadline = _defaultDeadline();
        bytes32 updateDigest =
            registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.14.0", "hash-b", 1, updateDeadline);
        bytes memory updateSignature = _signDigest(VALIDATOR_PRIVATE_KEY, updateDigest);

        vm.expectRevert(
            abi.encodeWithSelector(VersionRegistry.NonIncreasingTimestamp.selector, BASE_TIMESTAMP, BASE_TIMESTAMP)
        );
        registry.attestUpdate(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.14.0", "hash-b", 1, updateDeadline, updateSignature
        );
    }

    function test_attestFirst_revertsWhenTupleAlreadyInitialized() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        staking.setValidatorSecp(VALIDATOR_ID, secpPubKey);

        uint64 firstDeadline = _defaultDeadline();
        bytes32 firstDigest = registry.buildDigest(VALIDATOR_ID, BASE_TIMESTAMP, "v0.13.0", "hash", 0, firstDeadline);
        bytes memory firstSignature = _signDigest(VALIDATOR_PRIVATE_KEY, firstDigest);
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, BASE_TIMESTAMP, "v0.13.0", "hash", 0, firstDeadline, firstSignature
        );

        uint64 nextTimestamp = BASE_TIMESTAMP + 300;
        uint64 secondDeadline = _defaultDeadline();
        bytes32 secondDigest = registry.buildDigest(VALIDATOR_ID, nextTimestamp, "v0.13.0", "hash", 1, secondDeadline);
        bytes memory secondSignature = _signDigest(VALIDATOR_PRIVATE_KEY, secondDigest);

        bytes32 tupleHash = keccak256(abi.encode(VALIDATOR_ID, secpPubKey));
        vm.expectRevert(abi.encodeWithSelector(VersionRegistry.TupleAlreadyInitialized.selector, tupleHash));
        registry.attestFirst(
            VALIDATOR_ID, secpPubKey, nextTimestamp, "v0.13.0", "hash", 1, secondDeadline, secondSignature
        );
    }

    function test_getLatestVersion_revertsForMissingTuple() public {
        bytes memory secpPubKey = _validatorSecpPubKey();
        bytes32 tupleHash = keccak256(abi.encode(VALIDATOR_ID, secpPubKey));
        vm.expectRevert(abi.encodeWithSelector(VersionRegistry.TupleNotInitialized.selector, tupleHash));
        registry.getLatestVersion(VALIDATOR_ID, secpPubKey);
    }

    function test_acceptOwnership_revertsForNonPendingOwner() public {
        registry.transferOwnership(address(0xBEEF));

        vm.expectRevert(abi.encodeWithSelector(Ownable2StepLite.NotPendingOwner.selector, address(this)));
        registry.acceptOwnership();
    }

    function test_ownershipTransfer_allowsPendingOwnerToAccept() public {
        address newOwner = address(0xBEEF);

        registry.transferOwnership(newOwner);

        vm.prank(newOwner);
        registry.acceptOwnership();

        _assertEqAddress(registry.owner(), newOwner, "unexpected owner");
    }

    function _defaultDeadline() private view returns (uint64) {
        return uint64(block.timestamp + DEFAULT_DEADLINE_WINDOW);
    }

    function _validatorSecpPubKey() private pure returns (bytes memory) {
        return abi.encodePacked(bytes1(0x03), VALIDATOR_X);
    }

    function _signDigest(uint256 privateKey, bytes32 digest) private returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(privateKey, digest);
        return abi.encodePacked(r, s, v);
    }

    function _assertTrue(bool value, string memory message) private pure {
        require(value, message);
    }

    function _assertEqU64(uint64 left, uint64 right, string memory message) private pure {
        require(left == right, message);
    }

    function _assertEqAddress(address left, address right, string memory message) private pure {
        require(left == right, message);
    }

    function _assertEqString(string memory left, string memory right, string memory message) private pure {
        require(keccak256(bytes(left)) == keccak256(bytes(right)), message);
    }
}
