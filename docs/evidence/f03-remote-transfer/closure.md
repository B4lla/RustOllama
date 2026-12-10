# F03 adquisición remota directa — aceptación diferida

Resolver Cargo.lock/toolchain antes de ejecutar. Sólo fixtures descartables.

```sh
python scripts/validation/f03_remote_transfer.py
cargo test --locked -p ai-model-store --features shared-cas-lab --test store remote_transfer_
cargo test --locked -p ai-model-store --features shared-cas-lab,remote-http-lab
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab,remote-http-lab -- -D warnings
```

5 Rust y 2 SQL escritas, no ejecutadas. Validar upgrades con datos, ledger scope/activación/intento, reopen/range, exceso/truncado/corrupción, cuota y consentimiento, publicación directa y admisión, terminal cleanup. Falta prueba de servidor HEAD/redirect/TLS/GET, worker y retry, crash entre writes y transición, disco lleno, Windows/Linux ACL, reconciliación de staged/huérfanos, reservas físicas y backups, auth y runtime. No cierre F03.
