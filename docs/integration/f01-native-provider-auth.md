# Native provider account lifecycle

First step: canonical native subscription account bindings reserve the native- reference namespace, use an opaque non-secret digest of reviewed identity/profile generation, and retain exact historical revocation. Trusted host must independently authenticate before recording. Same receipt retries only at the expected successor epoch; a revoked native proof cannot create a new epoch. Generic vault references cannot impersonate native bindings. No new SQL schema or secret store. The digest is not a grant. Different provider IDs cannot overwrite a native account slot. One regression added, not executed.

```sh
cargo test -p ai-persistence --test provider_metadata
```
