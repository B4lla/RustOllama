# Explicit canonical storage host

Linux offline command lab-canonical-storage imports an exact GGUF from binary stdin only with explicit confirmation, expected revision, digest, length and caller-selected limits; uses the existing F01 lease and CAS, no model-store fallback, download or activation. Verify uses the same canonical binding and reports prefix metadata rather than tensor validation. Audit and backup candidate preflight provide bounded physical diagnostics without cleanup/export authorization. Existing F03 laboratory CLI is unchanged.

Added a daemon regression source exercising import, verify, audit, backup preflight and duplicate revision rejection. Updated only the ai-persistence lockfile edges for packages already present (ai-gguf-format, ai-provider-gateway, ring, zeroize); full graph is unresolved (provider-gateway Windows dependencies absent from lock). No resolver, build, test, real migration or manual CI executed.

```sh
cargo test -p ai-daemon --test canonical_storage
cargo run -p ai-daemon -- lab-canonical-storage --help
```

## Native provider review

Shared offline GPUI/Floem provider panel reads the first page of canonical account epochs and saved sessions under the existing exclusive F01 lease and kernel owner binding. Opaque vault and thread references are excluded from the projection. Displays historical revocation, expired/changed capabilities and closed sessions in EN/ES; no inference, usage refresh, authentication or reconnection. Explicit database mode takes precedence over declared fixture review on this panel. Regression source verifies revoked account/session projection and read/poll/cancel-only service controls. Not executed.
