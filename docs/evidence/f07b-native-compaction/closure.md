# F07b — native compaction

16 pruebas Rust nuevas escritas, no ejecutadas: effective input/400k, precedence, native owner, host disabled and reported count, deferred settings, unsupported/busy, ack/claim, mismatch, no reduction/unknown count, scope/instance, timeout/reconciliation, revoke/terminal, reset.

```sh
cargo test --locked -p ai-provider-gateway --test compaction --test lifecycle --test codex --test claude
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No se ha llamado a proveedor, no se ha compactado sesión real, medido ahorro ni comprobado términos, autenticación, IPC o persistencia. F07b/F13a/F14a abiertas.

Endurecimiento F07b: planificación de settings separada (Trigger::Settings), nunca cambia configuración por botón compactar o before-turn; exige revisión confirmada. Plan liga evidencia y vigencia live, usa sólo métricas frescas del contexto cuyo revision coincide con observación nativa; terminal after debe observarse desde dispatch y coincidir con revisión viva. No se amplía capability negociada para configurar. Cuarentena limitada al lease/claim exacto, no afecta futuras encarnaciones. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de serializar dispatch, verificar métricas/revisión/identidad reales y persistir la exclusión.
