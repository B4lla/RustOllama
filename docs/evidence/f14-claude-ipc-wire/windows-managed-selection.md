# Managed Windows selection and journal durability

The SID-bound Windows catalog now transfers its Access authority into the managed journal and retains it for each directory-entry durability barrier. A failed barrier denies selection or propagates a journal error. The barrier is probed before transferring the journal to the dispatcher. Managed profile preparation rechecks native DACLs on home, config, temp and AppData paths before launch/resume. A read-only inventory rechecks native owner and store/profile access. Offline register/create/remove latch the catalog on failed flush, avoiding additional mutations after uncertainty.

This is a managed selection API, not an actual Windows durability implementation. Access must still supply a real directory-entry barrier; the legacy offline Journal retains its existing separate barrier behavior. No launcher, UI or provider activation. No new dependency or database migration. Not compiled or tested.
