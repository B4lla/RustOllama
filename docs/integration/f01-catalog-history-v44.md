# F01 catalog and conversation consumers

Integrates canonical PR #1 label/title and exact message replay APIs without replacing existing F01 scope resolution, selected-message read or maintenance APIs. Project IDs, paths and grants are unchanged. Named chat creation is atomic; deletion removes the title via migration 0043. Exact message retries preserve the original sequence and timestamp; different body/role or deleted/foreign chat is refused. No secret, raw content logging, or automatic naming. Existing fixture backup guard remains fail-closed for names/titles until reconciliation.

Regression sources written for names, owner checks, retired/deleted identities, transactional creation and exact replay. No builds, tests, actual migrations or manual CI executed. CLI/UI consumers and further canonical APIs follow separately.
