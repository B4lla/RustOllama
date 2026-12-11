# 0.0.54 — Validación diferida de migraciones transversales

Código escrito sin ejecutar. No usar DB con datos sensibles. Resolver Cargo.lock/toolchain de F00 antes de los comandos Cargo.

```sh
python scripts/validation/f00_f01_integration.py
python scripts/validation/f01_cross_phase_migrations.py
python scripts/validation/f01_backup_manifest.py
cargo test --locked -p ai-persistence --test migration_atomicity --test backup_inventory --test backup_manifest --test maintenance_jobs --test restore_audit
cargo test --locked -p ai-daemon --test smoke --test diagnostic --test supervised_maintenance
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

- Matriz de todos los orígenes v1–v16, init v17, versión desconocida/repetida, DDL conflictivo tardío rollback completo, preservación de datos y comprobación de foreign_keys.
- CAS: cross-owner/scope, blob inexistente, hash incorrecto, no reemplazo, pin/lease, liberación tardía, tombstone y referencias consumidoras.
- Revisiones: parent equivocado, epoch y secuencia, tag tombstone, FK exacta, discrepancias de tiempos.
- Scheduler: pausa/start, revision stale, idempotency, fencing de intentos, worker ocupado, retry antes de dispatch, Unknown tras pérdida de host, release y expiración, reloj y restore. Los fixtures no prueban ejecución/limpieza física.
- Questions: CAS de sesión equivocada, parcial/final, idempotencia, expiración, cancelación, state terminal y no efecto sobre run. No prueban schema semántico de respuestas ni autorización.
- Verificar inventory de v1–v17 y bloqueo de backup/audit cuando exista cualquier nueva fila; no inferir inventario CAS real. En Windows y Linux, registrar versiones y salidas reales.

F00/F01 y dependencias de producto abiertas. Consultar docs/persistence/MIGRATION_COVERAGE.md.

Integración #18 → #1: migración 0044_credential_journal.sql incorpora los checkpoints locales credential_registry y credential_authority de aec53b6 a la única secuencia F01, sin modificar 0040 (fence/recibos de política remota). Impide REPLACE, reinicio de revisión, cambio de owner, borrado y segundo principal; autoridad requiere registry previo. Inventario de backups incluye ambas tablas y bloquea snapshot de laboratorio ante cualquier fila; test de upgrade v43 y test de backup escritos. No almacena bytes de secretos; no autentica Windows ni autoriza restauración de producto. Los dos niveles no son permisos alternativos: todo efecto remoto requiere política F01 y broker #18. CI y reconciliación de llamadas/lease/identidad aún pendientes.
