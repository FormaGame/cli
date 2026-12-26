# Namespace schema 1

Store each ownership record as UTF-8 TOML at namespaces/ID.toml. Require integer schema 1 and a [namespace] table. Its id matches the filename and [segment grammar](package.md), display_name is a nonblank string without control characters and status is active or suspended.

Require one [owner] and allow zero or more [[maintainers]] and [[contributors]]. Each has provider github, a positive immutable account_id represented as a canonical decimal string and an optional username for display. Reject unknown record fields and duplicate accounts across roles. Membership comparisons use provider and account_id. Only active owners and maintainers pass the publisher check.

The discovery index contains integer schema 1 and a namespaces array of up to 512 unique valid namespace IDs. The client reads the corresponding records for membership listings. Direct permission checks read the requested record independently of this index. Registry operators must maintain the index as trusted registry data. A claim must never modify the index.

A claim may only add namespaces/ID.toml for an available ID outside the built-in and policy reservations. The proposed owner is the authenticated requester, with no additional members. The trusted review process must check the actual submission author and complete diff against current ownership and policy immediately before acceptance. Reject unrelated edits and require separate review for transfers and membership changes. The [governance simulator](../governance.md) implements these checks locally. Only owners can propose membership changes and transfers. Invitations and transfers require recipient consent and independent approval.
