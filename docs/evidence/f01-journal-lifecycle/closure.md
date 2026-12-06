# F01 0.0.46 — cierre diferido, desarrollo sin ejecución

| Bloque | Código | Pendiente de aceptación |
|---|---|---|
| Journal de mantenimiento | Migración v11, triggers, integridad, lectura CLI | SQL independiente, SQLx, rollback, restore, volumen, upgrade v1–v10 |
| Auditoría de restore | Comparación terminal de trabajos, inventario acotado y cuarentena esperada | Ejecutar pruebas; identidad autenticada, CAS, cifrado, política de reconciliación |
| A5/D18 lifecycle | Contrato monotónico, listener diagnóstico, rechazo sin renovación | Ejecutar Rust; host de producto, leases reales, eventos scheduler, shutdown/admisión, Windows, UI, tray, huérfanos |

No se ejecutó el proyecto, compilación, tests Rust, Python ni SQLite de esta entrega. Las pruebas nuevas son código sin evidencia de resultado. F00/F01 y F02–F25 siguen abiertas. Continuar con integración de identidad por aplicación y host del lifecycle, storage cifrado y shell nativo cuando sus decisiones/gates lo permitan; no confundir aplazamiento de ejecución con aceptación. Conservar D212–D247, A1–A5 y PLAN.md intactos.

Reproducción futura con fixtures descartables: `python -B scripts/validation/f01_maintenance_history.py`; `python -B scripts/validation/f00_f01_integration.py`; `cargo test --locked -p ai-domain lifecycle`; `cargo test --locked -p ai-persistence --test maintenance_jobs --test restore_audit --test migration_atomicity --test backup_manifest`; `cargo test --locked -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance --test crash_recovery`; `cargo test --locked -p ai-daemon --bin ai-daemon diagnostic`; luego scripts de validación Windows/Linux tras lockfile revisado.
