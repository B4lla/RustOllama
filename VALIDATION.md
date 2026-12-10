# Validación — 0.0.87 / F01–F03–F09

## PR-01: primer arranque y registro SQL

Rust 1.85.1 en Linux. Cuatro pruebas nuevas del bootstrap de persistencia y
dos casos reales del daemon (comando de una vez y arranque en foreground).
El registro coincide con 41 archivos SQL ordenados; se probaron todas las
actualizaciones desde v1 a v40 y las colisiones con rollback. El smoke manual
comprobó que la CLI rechaza arrancar una v1, la actualiza explícitamente a
v41, la reabre y pasa el check de integridad.

Lockfile versionado y manifiesto regenerado para el árbol completo. Clippy
estricto y formato global no están verdes: siguen advertencias y formateo
preexistentes fuera de este cambio. CI F01 acotado repite los tests/build
en Windows y Ubuntu, sin implicar aceptación de toda la PR. No incluye
CRUD de proyectos/conversaciones, backup cifrado ni ACL de Windows.

## Evidencia histórica (antes de este incremento)


Desarrollo sin ejecución. v41 añade cuotas y recibos, preflight físico, candidatos de retención y protocolo de GC manual limitado a huérfanos nunca registrados, con recuperación de intentos inciertos. Ocho tests nuevos escritos (siete contratos y rollback); fixtures y matriz legacy actualizados. Ninguna ejecución de Rust, SQLite, Python, CI, fmt, clippy o build; revisión estática parcial, no aceptación. Sin nuevas dependencias (fs2 existente). Inventario estático: 129 tablas, 41 migraciones, cinco tablas/tres views/un índice/22 triggers nuevos. Lockfile, SHA256SUMS y reconciliación PR #2/#4 pendientes. Evidencia anterior conservada en docs/evidence/f03-cas-quota-retention/validation-0.0.86.md. Ver ADR-089.

## Incremento F01: cola y reloj reconciliados

Base: `fa440f9b269545e2cdca64b42f0c46f78327d5f7` (0.0.87/v41). Ocho pruebas escritas; Rust y CI no ejecutados. Para el alcance, los casos y los comandos, ver `docs/evidence/f01-maintenance-reconciliation/closure.md`. El manifiesto se actualiza sólo para archivos del incremento; la comprobación global del árbol sigue pendiente.

## F01: recuperación exacta del check fijo

`python3 scripts/validation/f01_exact_check_recovery.py -v`: 5/5 sobre SQLite 3.53.1 en memoria. Tres pruebas Rust escritas, no ejecutadas. Sin cambios de migraciones ni dependencias. Ver `docs/evidence/f01-exact-recovery/closure.md`.
