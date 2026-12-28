// SPDX-License-Identifier: MIT
pragma solidity >=0.8.0;

contract Pricing {
    uint256 public opensAt;

    function fee(uint256 amount, uint256 bps) public pure returns (uint256) {
        require(bps <= 10000, "bps");
        return amount * bps / 10000;
    }

    function quote(uint128 amount, bool member) external view returns (uint256) {
        require(block.timestamp >= opensAt, "closed");
        uint256 cost = fee(amount, member ? 25 : 100);
        return cost < 5 ? 5 : cost;
    }

    function pack(uint64 a, uint64 b, uint128 c) external pure returns (uint256) {
        return (uint256(a) << 192) | (uint256(b) << 128) | c;
    }

    function average(uint256 a, uint256 b) external pure returns (uint256) {
        unchecked { return (a & b) + ((a ^ b) >> 1); }
    }
}
