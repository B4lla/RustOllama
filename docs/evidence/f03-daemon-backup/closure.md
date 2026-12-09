# F03 daemon CAS Windows — aceptación diferida

Resolver Cargo.lock/toolchain/audit antes de ejecutar. Windows de prueba con perfil descartable, CAS sintético, ACL verificadas; no credenciales ni datos reales.

```powershell
cargo test --locked -p ai-daemon --features windows-cas-backup-lab
cargo clippy --locked -p ai-daemon --all-targets --features windows-cas-backup-lab -- -D warnings
cargo run --locked -p ai-daemon --features windows-cas-backup-lab -- lab-cas-backup-help
```

2 pruebas parser escritas, no ejecutadas. Validar rechazo args, feature off, keyring usuario actual/ausencia/error/readback/no overwrite y falta de clave antigua, política/slot/step/restore/recover real en fixtures, stop y reanudación, ACL/reparse/volumen local, no log de secretos, comportamiento sin sesión, crash entre claim/intent/copia/receipt. No prueba OS, servicio instalado, backup producto ni gate cerrado.
