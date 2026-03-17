// SPDX-License-Identifier: MIT
pragma solidity 0.8.24;

import {VersionRegistry} from "../src/VersionRegistry.sol";
import {ScriptBase} from "./ScriptBase.s.sol";

contract DeployVersionRegistryScript is ScriptBase {
    function run() external returns (VersionRegistry registry) {
        uint256 deployerPrivateKey = vm.envUint("DEPLOYER_PRIVATE_KEY");
        address defaultOwner = vm.addr(deployerPrivateKey);

        address initialOwner = _optionalEnvAddress("VERSION_REGISTRY_OWNER", defaultOwner);

        vm.startBroadcast(deployerPrivateKey);
        registry = new VersionRegistry(initialOwner);
        vm.stopBroadcast();
    }
}
