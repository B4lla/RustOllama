# F19b — RemoteRunner

14 pruebas Rust nuevas escritas, no ejecutadas: harness/cleanup, autorización/model missing, read-only/epoch, effective backend, tool broker, disconnect, revoke, receipt expiry, snapshot pin, usage/context budget y replay.

```sh
cargo test --locked -p ai-node-agent --test remote_runner --test control --test contracts
cargo test --locked -p ai-workspace --test sync
cargo clippy --locked -p ai-node-agent --all-targets -- -D warnings
```

Resolver Cargo.lock/toolchain primero. No se ha ejecutado inferencia, red, proceso, prueba física, reserva ni aislamiento. F19b sigue abierta; no afirmar éxito hardware ni ahorro.

Endurecimiento F19b: prepare_completion verifica resultado del Harness y autoridad/reserva activa antes de parada, conserva digest/proceso/evidencia/usage; finish exige cleanup de ese proceso y pin/reserva/efectos sin requerir reserva aún activa. Pérdida, vencimiento o cancelación invalidan completion incluso durante teardown; resultado tardío no acredita éxito. Artefactos de herramientas retienen hash de request/result, bytes y evidence, cap 8 MiB total. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de verificar permiso vivo entre efectos, identidad, materialización, redacción y release físico.
