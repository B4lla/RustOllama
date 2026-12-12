# F22 on the common runtime

PR #27 0a83a0faf6dd817ba1e0ec9dcc89eb92b38d7183. Imports the Intel Arc/OpenVINO capture and native probe
laboratory, full task compatibility evidence, digest identity, serial
pool coordinator, auxiliary task routing, session journal, artifact
cache and tests. Existing CPU/CUDA profile and resident runner remain;
Vulkan requires explicit GPU layers and is explicitly rejected by the
CPU/CUDA resident pool. A synthetic graph or device label is not a
verified hardware capability. The new F22 pool coordinator is not
automatically attached to F21 reservations or F20 supervisor.

Preserve F23 mTLS, F20 node control and F24 receipt features in
runtime-llamacpp. Native Arc/OpenVINO launch stays behind explicit
features and reviewed probe manifests. Include native C++ helper
sources and fixtures, but do not build or launch them.

Pending: bind common physical pool observations and F21 ledger to F22
coordinator, real Intel driver/backend acceptance, runtime owner and
product UI, lockfile resolution and checksums. No CI/builds/tests or
physical measurements run in this integration.

```sh
cargo test -p ai-runtime --features native-probe-lab
cargo test -p ai-runtime-llamacpp --features arc-lab,rpc-mtls,rpc-journal,rpc-node-control,f24-experiments
```
