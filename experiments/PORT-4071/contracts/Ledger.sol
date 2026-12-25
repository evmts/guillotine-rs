// SPDX-License-Identifier: MIT
pragma solidity >=0.8.0;

contract Ledger {
    mapping(address => uint256) public balanceOf;
    uint256 public total;
    event Moved(address indexed from, address indexed to, uint256 amount);

    function deposit() external payable {
        balanceOf[msg.sender] += msg.value;
        total += msg.value;
    }

    function transfer(address to, uint256 amount) external returns (bool) {
        uint256 held = balanceOf[msg.sender];
        require(held >= amount, "balance");
        balanceOf[msg.sender] = held - amount;
        balanceOf[to] += amount;
        emit Moved(msg.sender, to, amount);
        return true;
    }
}
