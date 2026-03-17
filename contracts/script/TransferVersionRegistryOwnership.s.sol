// SPDX-License-Identifier: MIT
pragma solidity 0.8.24;

import {VersionRegistry} from "../src/VersionRegistry.sol";
import {ScriptBase} from "./ScriptBase.s.sol";

contract TransferVersionRegistryOwnershipScript is ScriptBase {
    function run() external {
        uint256 ownerPrivateKey = vm.envUint("OWNER_PRIVATE_KEY");
        address registryAddress = vm.envAddress("VERSION_REGISTRY_ADDRESS");
        address newOwner = vm.envAddress("NEW_OWNER_ADDRESS");

        vm.startBroadcast(ownerPrivateKey);
        VersionRegistry(registryAddress).transferOwnership(newOwner);
        vm.stopBroadcast();
    }
}
