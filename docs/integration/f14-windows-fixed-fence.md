# F14 Windows fixed fence: read-side reconciliation

Source: PR #24 `65c61332a3b824e6007b7746592dc48569d51548`, base PR #30 `71149ff7ade8e55c298345e7e29d35423d4c3030`.

- Reuse the exact v2/v3 fixed-record decoder and idle rules, including malformed, interrupted provisioning and retained pending state. No new dependencies or enabled features.
- Route catalogue availability (open, ready, staging inspection, selection and selection revalidation), session binding, dispatcher handoff, metadata rename and staging removal through the existing Windows record barrier. Existing Linux rules and journal owners remain unchanged.
- Keep absence compatible with the legacy read path; it is **not** evidence of provisioned Windows readiness. Idle is not a login, authority or process-absence grant. The existing cooperative journal lease remains mandatory.
- No writer, provisioning, release, recovery, managed launch, ACL or IPC is activated. Native controller, principal/ACL, journal flush and its dependencies from #24 still need reconciliation before exposing Windows UI or commands. Old binaries and hostile replacement are not covered.
- Two Windows regressions written, not executed. No build, test, validator, manual CI, native session, or migration executed. Cargo.lock and SHA256SUMS verification/update remain pending.
