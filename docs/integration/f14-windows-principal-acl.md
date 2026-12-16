# F14 Windows principal, ACL and journal reconciliation

Source #24 `65c61332a3b824e6007b7746592dc48569d51548`; base #30 `72c7e69cb9df06b4e2b08dcaff948b4034b35df4`.

- Import the original Principal and ACL modules with pinned opt-in features, keeping existing Codex/MCP and nonoptional win32job dependencies.
- Connect the current SID-derived owner and private directory checks to the existing native catalogue via inspect_private_profiles. It acquires the original existing journal, checks control-file ACLs before/after, rejects a pending fixed fence and reports only profile availability, not login or identity proof of a subscription.
- Preserve SelectionBinding and existing journal implementation; add the original host-provided durable flush hook and propagate failures. No physical Windows volume barrier is installed here. Legacy lab routes are unchanged.
- Retain the Windows private-directory guard inside Profiles so later native selection can reuse it; strengthen Prepared::verify to reject executable/workspace overlap with any registered profile (all platforms).
- Original principal/ACL tests imported and one journal regression written, none executed. No default activation, provider execution, new database, automatic recovery, credential operation, build, validation or manual CI. The complete native controller, ACL provisioning and physical flush host, IPC/UI and Cargo.lock/SHA256SUMS remain pending. Review dependency MSRV/license before enabling.
