# F14 Windows foreground controller integration

Source #24 `65c61332a3b824e6007b7746592dc48569d51548`; base #30 `346cd3299bdf7a3514b3be344b80980d19b9f3ac`.

- Connect the fixed operation modes and exact review token to the existing native catalogue, SID, private profile checks, signed installation pin and durable fence. Account-only auth uses private home; open/resume need a workspace. No arbitrary CLI flags or inherited environment.
- Opt-in local foreground controller runs only after direct console confirmation, a fresh review and fixed Pending publication. Atomically contain suspended process and verify original identity before resume. Retain Job until independently confirmed empty and explicit release. Diagnostic output is bounded and redacted. No managed dispatch, UI, IPC, or automatic login.
- Connect restart recovery with same-installation volume/MachineGuid binding, uptime check and explicit local confirmation. It is not proof against snapshot rollback or independent sessions. No automatic release on failures.
- Fix missing AccountId qualification in prior profile-maintenance block. Existing product/instance lease integration and canonical provider authority remain outstanding. New opt-in feature only, no additional dependencies, no build, tests, validation, CI manual or execution. Windows behavior unverified; Cargo.lock and SHA256SUMS pending.
