# Windows fixed record maintenance and recovery review

Source #24 `65c61332a3b824e6007b7746592dc48569d51548`, base #30 `3157ae37ddeb1d2e11c866e22054e9f870f69876`.

- Replace the partial read-only fence module with the original complete fixed-record implementation, retaining the two catalogue regressions; use an opt-in maintenance feature for host-specific helpers.
- Separate managed-reservation checks from idle admission so exact pending recovery reviews work without opening the idle catalogue. Preserve Linux token bytes and reject simultaneous legacy/fixed markers.
- Add native recovery review under the original existing journal and actual SID/ACL checks. No process absence or release grant.
- Connect offline initial fixed-record provisioning and resume of an intact Provisioning record to the existing #24 NTFS volume barrier, ACL creation, exact human confirmation and current catalogue digest. No recovery of Pending via this entry. No CLI/IPC exposed; trusted offline host must retain the product instance lease. No automatic launch or activation.
- Source tests imported, none executed. Real Windows volume access, instance-lease adapter, full pending recovery, profile provisioning/controller, Cargo.lock and SHA256SUMS remain pending. No new dependencies, build, validation or manual CI.
