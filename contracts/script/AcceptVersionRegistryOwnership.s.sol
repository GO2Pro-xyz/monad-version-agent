// SPDX-License-Identifier: MIT
pragma solidity 0.8.24;

import {VersionRegistry} from "../src/VersionRegistry.sol";
import {ScriptBase} from "./ScriptBase.s.sol";

contract AcceptVersionRegistryOwnershipScript is ScriptBase {
    function run() external {
        uint256 pendingOwnerPrivateKey = vm.envUint("PENDING_OWNER_PRIVATE_KEY");
        address registryAddress = vm.envAddress("VERSION_REGISTRY_ADDRESS");

        vm.startBroadcast(pendingOwnerPrivateKey);
        VersionRegistry(registryAddress).acceptOwnership();
        vm.stopBroadcast();
    }
}
