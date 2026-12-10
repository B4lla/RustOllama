# F03/F19 data plane CAS — aceptación diferida

Resolver Cargo.lock (no presente en esta rama), MSRV, dependencias rustls/aws-lc-rs y auditoría antes de ejecutar.

```sh
cargo generate-lockfile
cargo test --locked -p ai-node-agent --features cas-replication-lab
cargo test --locked -p ai-model-store --features shared-cas-lab
cargo clippy --locked -p ai-node-agent --all-targets --features cas-replication-lab -- -D warnings
```

4 Rust escritas, no ejecutadas: exact body/end frame, grant mismatch, ledger spent/reopen/complete, scope/expiry/route rejection. Falta fixtures TLS mTLS CA/pin/SAN/ALPN y conexión real, revoked cert/epoch, replay tras crash, interrumpir antes/después de CAS put/ACK, cuota, par model/manifest, tombstone destino y purga, throttle, timeout, Windows ACL, rutas y pruebas físicas. No credenciales, sockets, datos ni pruebas reales. No cierre de gates.
