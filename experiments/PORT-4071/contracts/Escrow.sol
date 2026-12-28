// SPDX-License-Identifier: MIT
pragma solidity >=0.8.0;

contract Escrow {
    struct Deal { address buyer; uint64 deadline; bool settled; uint256 amount; }
    mapping(uint256 => Deal) public deals;
    mapping(address => mapping(address => uint256)) public credit;
    uint256 public opened;
    error Late(uint64 deadline);
    event Settled(uint256 indexed id, address indexed seller, uint256 paid);

    function open(uint64 duration) external payable returns (uint256 id) {
        require(duration >= 1 hours && msg.value != 0, "terms");
        id = opened++;
        deals[id] = Deal(msg.sender, uint64(block.timestamp) + duration, false, msg.value);
    }

    function settle(uint256 id, address seller, uint16 share) external {
        Deal storage deal = deals[id];
        require(deal.buyer == msg.sender && !deal.settled, "state");
        if (block.timestamp > deal.deadline) revert Late(deal.deadline);
        require(share <= 1000, "share");
        uint256 paid = deal.amount * share / 1000;
        deal.settled = true;
        credit[seller][msg.sender] += paid;
        credit[msg.sender][seller] += deal.amount - paid;
        emit Settled(id, seller, paid);
    }

    function clamp(int64 x, int64 lo, int64 hi) external pure returns (int64) {
        return x < lo ? lo : x > hi ? hi : x;
    }
}
