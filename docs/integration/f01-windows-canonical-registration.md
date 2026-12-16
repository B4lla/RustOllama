# F01/F18 Windows canonical account publication

Uses the schema-47 SID binding from `c5e615d5958bcae65801ae02972f9d35d928e122` and the existing F01 native account epoch and F18 suspended service. Explicit owner binding requires verified suspended F18; normal startup and recovery never bind a new owner. Canonical latest-account metadata can be paged and correlated with native profiles and broker revocation; it is not current login.

Registration holds the exact native journal, independent Authority, signed executable, SID and product lease across the canonical epoch write, proof readback and subsequent broker/native recheck. An ambiguous write or post-write failure requires reconciliation, not automatic retry or a launch. Review of a registered account requires the same proof and a nonrevoked epoch. No provider operation, session grant, broker enable, external IPC or UI is exposed. Independent official identity, credential isolation and no-extra-charge observation are still required; status diagnostics cannot construct the Authority.

Native scopes are not yet bound to Windows canonical workspace/session metadata. No managed dispatch is enabled. No builds, tests, validation, manual CI, dependency lockfile or checksum updates.
