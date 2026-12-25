// SPDX-License-Identifier: MIT
pragma solidity >=0.8.0;

contract Batch {
    mapping(uint256 => uint256) public slot;

    function fill(uint256[4] calldata values, uint8 count) external returns (uint256 sum) {
        require(count <= 4, "count");
        for (uint256 i = 0; i < count; i++) {
            slot[i] = values[i];
            sum += values[i];
        }
    }

    function largest(int256[4] calldata values) external pure returns (int256 best) {
        best = values[0];
        for (uint256 i = 1; i < 4; i++) if (values[i] > best) best = values[i];
    }
}
