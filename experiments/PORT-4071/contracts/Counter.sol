// SPDX-License-Identifier: MIT
pragma solidity >=0.8.0;

contract Counter {
    uint256 public count;
    uint256 public limit;
    event Bumped(address indexed who, uint256 count);

    function bump(uint256 by) external returns (uint256) {
        require(by > 0 && by <= 100, "range");
        uint256 next = count + by;
        require(next <= limit, "limit");
        count = next;
        emit Bumped(msg.sender, next);
        return next;
    }
}
