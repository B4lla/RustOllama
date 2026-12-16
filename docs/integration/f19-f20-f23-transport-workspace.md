# Shared node contracts, transport and workspace synchronization

Sources #29 58c636f7dfdf4669c71d2a2f29fcaddcfb7e3371, #14 2d33c0bb684dc41247ef37b9bfdfd409289919d4. The existing F20 admission, journal, storage,
supervisor and distributed scheduler are preserved. The F19 control,
inventory, resource and supervisor modules move into ai-node-contracts;
the public node-agent modules re-export the same types. The existing
runtime and agent-core dependency alias now resolves to this shared crate,
preventing a Cargo dependency cycle when the node agent depends on the
runtime and agent-core for F23 and F19c/d. Existing cooperative memory
reservations and atomic joint release remain unchanged.

F23 route policy, inventory, mTLS, relay, sessions, journal ledger and
SSH profile are integrated into the runtime. The Linux transport host
and local stop dispatcher are opt-in. The transport-only release path
explicitly rejects live/uncertain memory leases before mutating its
ledger: the F20 owner must coordinate joint release. No second F20
journal implementation, no physical remote launch, no network listener
or auto-start. TLS key provisioning and credential-pairing parts of #29
remain pending due to F18/control-state conflicts. The host can register
pending trust but cannot claim physical key custody. 
F19 workspace sync imports local mirror, verified chunk transfer,
snapshot, conflict review, journal, overlay, durable result artifacts and
remote runner with existing F04 and Harness. Feature-gated runner is not
a physical process or network endpoint. Its separate blob store is a
candidate, not the canonical F03 CAS; bridge and scope mapping required.

Remaining: joint F20 transport retirement, F18 authenticated TLS key
custody and pairing, F01/F03 sync ownership and storage, remote execution
and native watcher/IPC, physical LAN acceptance. Cargo.lock needs actual
resolution (new crate and TLS deps), no CI/build/test performed.

```sh
cargo test -p ai-node-contracts
cargo test -p ai-runtime-llamacpp --features rpc-mtls,rpc-journal,rpc-node-control
cargo test -p ai-node-agent --features rpc-transport-host,remote-workspace-lab
cargo test -p ai-workspace
cargo test -p ai-daemon --features rpc-transport-host
```
