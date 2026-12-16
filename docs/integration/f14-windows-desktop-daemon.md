# F14 Windows desktop and daemon handoff

Source #24 `65c61332a3b824e6007b7746592dc48569d51548`, base #30 `adf3451efeee853daf909c6e285f08d7ddc146bf`.

- Adapt the existing #24 desktop controller, generation handling, expiring requests, pinned daemon and exit-code projection to the single #30 foreground owner. Inventory no longer requires a selected binary. No UI/IPC authorization grant; child repeats review and local RUN and RELEASE confirmations.
- Expose the opt-in daemon CLI with original closed argument grammar and exit-code projection; account-scoped auth, explicit profile/store provisioning, fence review/recovery, signed verification. No parallel launcher. Initial store uses exclusive ACL creation and existing Instance::initialize.
- Reuse the product instance lease without SQLite for maintenance; no implicit lock/database creation. ACL checks bracket that lease. No staging discard or profile removal CLI in this block.
- Imported existing desktop/controller regressions, not executed. Default features unchanged; no compilation, validation, manual CI or Claude run. Canonical registration, managed product dispatch, UI #31/#32, physical verification and lockfile/checksum reconciliation remain pending.
