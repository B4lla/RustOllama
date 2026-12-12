# F24 → F03 shared CAS bridge

This is a separate integration workspace until PR #5's `shared-cas-lab` and PR #25 are integrated. It deliberately does not introduce a second content store, initialize a CAS, or add a new central SQL migration.

The daemon must open its existing `SharedCas`, resolve the real owner/workspace/project via `Instance::f24_cas_scope`, then construct `Evidence` with its approved quota and CAS wall-clock timestamp. Use it with `trial::Supervisor::poll_stored` (not the legacy synchronous poll), passing the real host monotonic clock callback. The physical authority implements `verify_finished_for_storage` to authenticate the result and resource absence, including cleanup evidence; the supervisor rechecks authority and deadline after CAS returns. Raw bytes and readback precede Finished SQL and F21 release. For historical read use `Instance::f24_trial_archive` with the same scoped Evidence reader. No live campaign is created from archive data.

References use the existing F03 Artifact namespace and an exact project scope. Retry accepts only a matching live reference with verified bytes. Retired/corrupt/missing references do not authorize a result. The bridge does not create, retire or garbage-collect other references.

For Linux terminal local-quality artifacts, first obtain `Instance::f24_quality_export` (historical read only) or `Instance::f24_quality_for_publication` (live project only). Both resolve the completed SQL trial, verify the scoped Raw object, and compare the F20 terminal quality artifact with trace, placement, token count and digest. Drop the temporary Raw `Evidence` reader before borrowing the same SharedCas for `quality::publish` or `quality::read_verified`. The sealed export retains the exclusive Instance borrow throughout publication. A separate `f24-quality-<digest>` Artifact reference is checked and read back; retired projects may read but not publish, and retired references never revive. No production CAS activation or retention policy is introduced.

After the F03 dependency is available, check with:

```sh
cargo test --manifest-path integrations/f24-shared-cas/Cargo.toml
```

Not compiled or executed here. The concrete daemon authority, global gate, F03 retention/backup of raw and provenance objects, and daemon wiring are still pending. Raw storage alone is not proof of authenticity.
