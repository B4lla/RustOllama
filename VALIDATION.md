# Validación — 0.0.87 / F01–F03–F09

Desarrollo sin ejecución. v41 añade cuotas y recibos, preflight físico, candidatos de retención y protocolo de GC manual limitado a huérfanos nunca registrados, con recuperación de intentos inciertos. Ocho tests nuevos escritos (siete contratos y rollback); fixtures y matriz legacy actualizados. Ninguna ejecución de Rust, SQLite, Python, CI, fmt, clippy o build; revisión estática parcial, no aceptación. Sin nuevas dependencias (fs2 existente). Inventario estático: 129 tablas, 41 migraciones, cinco tablas/tres views/un índice/22 triggers nuevos. Lockfile, SHA256SUMS y reconciliación PR #2/#4 pendientes. Evidencia anterior conservada en docs/evidence/f03-cas-quota-retention/validation-0.0.86.md. Ver ADR-089.

## Incremento F01: cola y reloj reconciliados

Base: `fa440f9b269545e2cdca64b42f0c46f78327d5f7` (0.0.87/v41). Ocho pruebas escritas; Rust y CI no ejecutados. Para el alcance, los casos y los comandos, ver `docs/evidence/f01-maintenance-reconciliation/closure.md`. El manifiesto se actualiza sólo para archivos del incremento; la comprobación global del árbol sigue pendiente.

## F01: recuperación exacta del check fijo

`python3 scripts/validation/f01_exact_check_recovery.py -v`: 5/5 sobre SQLite 3.53.1 en memoria. Tres pruebas Rust escritas, no ejecutadas. Sin cambios de migraciones ni dependencias. Ver `docs/evidence/f01-exact-recovery/closure.md`.
