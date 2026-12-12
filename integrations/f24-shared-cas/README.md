# F24 → F03 shared CAS bridge

This is a separate integration workspace until PR #5's `shared-cas-lab` and PR #25 are integrated. It deliberately does not introduce a second content store, initialize a CAS, or add a new central SQL migration.

The daemon must open its existing `SharedCas`, resolve the real owner/workspace/project via `Instance::f24_cas_scope`, then construct `Evidence` with its approved quota and CAS wall-clock timestamp. Use it with `trial::Supervisor::poll_stored` (not the legacy synchronous poll). The physical authority must still authenticate the result and resource absence, including cleanup evidence. The supervisor persists raw bytes and readback before Finished SQL and F21 release.

References use the existing F03 Artifact namespace and an exact project scope. Retry accepts only a matching live reference with verified bytes. Retired/corrupt/missing references do not authorize a result. The bridge does not create, retire or garbage-collect other references.

After the F03 dependency is available, check with:

```sh
cargo test --manifest-path integrations/f24-shared-cas/Cargo.toml
```

Not compiled or executed here. The concrete daemon authority, global gate, F03 retention/backup of raw and provenance objects, and complete asynchronous archive read orchestration are still pending. Raw storage alone is not proof of authenticity.
