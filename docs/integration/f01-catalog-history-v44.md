# F01 catalog and conversation consumers

Integrates canonical PR #1 label/title and exact message replay APIs without replacing existing F01 scope resolution, selected-message read or maintenance APIs. Project IDs, paths and grants are unchanged. Named chat creation is atomic; deletion removes the title via migration 0043. Exact message retries preserve the original sequence and timestamp; different body/role or deleted/foreign chat is refused. No secret, raw content logging, or automatic naming. Existing fixture backup guard remains fail-closed for names/titles until reconciliation.

Regression sources written for names, owner checks, retired/deleted identities, transactional creation and exact replay. No builds, tests, actual migrations or manual CI executed. CLI/UI consumers and further canonical APIs follow separately.

## Offline consumers

Linux daemon: lab-create-named-chat, lab-rename-chat, lab-rename-project read at most 256 UTF-8 bytes from stdin before taking the existing lock. Explicit lab-list-named-chats and lab-list-named-projects emit escaped text; existing lab-list-chats/projects output is unchanged for captured-format compatibility. No automatic mutation or logging of names. The shared native --offline-db projection (GPUI/Floem) shows names/titles plus stable IDs with bounded ASCII escape previews; it remains read-only. IPC/UI editing not connected.

```sh
printf '%s' 'Project name' | ai-daemon lab-rename-project /private/data p
printf '%s' 'Conversation title' | ai-daemon lab-create-named-chat /private/data c
ai-daemon lab-list-named-projects /private/data w
ai-daemon lab-list-named-chats /private/data
cargo test -p ai-persistence --test catalog --test history
```
