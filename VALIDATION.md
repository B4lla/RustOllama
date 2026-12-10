# Validación — 0.0.87 / F01–F03–F09

## PR-01: copia conjunta SQLite/CAS

Cobertura: instantánea SQLite y blobs exactos, deduplicación, lease ocupado, no sobrescritura, rechazo de archivo faltante/corrupto, historial y tombstones. Restauración aislada: lectura verificable tras reabrir, rotación de claves, rechazo de recibo/UID/esquema incorrectos o CAS no coincidente y bloqueo de destinos interrumpidos. [Restauración](docs/adr/103-isolated-fixture-sqlite-cas-restore.md). [Exportación](docs/adr/102-atomic-fixture-sqlite-cas-export.md).

## PR-01: almacén Windows DPAPI

Linux valida el journal y sus guardas con protector de prueba. Windows Actions debe validar DPAPI para el usuario del runner y restaurar una copia hecha antes de rotar; el equipo del usuario no se ha probado. [Comandos y límites](docs/adr/101-windows-dpapi-backup-vault.md).

## PR-01: generaciones de claves de copia

Cobertura: rotación y restauración previa, selector manipulado, ausencia sin fallback, formato anterior explícito, rotación obsoleta y confirmación perdida. [Comandos y límites](docs/adr/100-backup-key-generations.md).

## PR-01: restauración aislada de fixtures cifrados

Cobertura: autenticación y recibo antes de staging, destino dedicado sin reemplazo, cuarentena SQL, fuente intacta, y rechazo de historial o CAS aun autenticados. [Comandos y límites](docs/adr/099-sealed-fixture-restore.md).

## PR-01: sobre cifrado autenticado

Pruebas con SQLite sintético y blobs en memoria: ida y vuelta exacta, claves incorrectas, cabecera o ciphertext manipulados, truncado, bytes extra, límites, publicación sin sobrescritura y rechazo de historial. [Comandos y límites](docs/adr/098-authenticated-backup-envelope.md).

## PR-01: preflight físico de SQLite/CAS

Pruebas con blobs sintéticos: deduplicación, presupuesto, lease ocupado, adjuntos revocados y derivados, ausencia, corrupción a igual longitud, staging pendiente y CLI de contadores. [Comandos y alcance](docs/adr/097-backup-content-preflight.md).

## PR-01: auditoría de supresiones y reinicio

Linux, Rust 1.85.1, Cargo `--locked --offline`: cinco pruebas de auditoría de contenido, doce smoke del daemon y cuatro de cierre/arranque/copia (una auxiliar ignorada en ejecución normal; invocada por el test de terminación real). Se corrigió el binding mutable del fixture de reinicio. Windows: pendiente de GitHub Actions en este incremento; la nueva CLI de auditoría está limitada a Linux. [Comandos y alcance](docs/adr/096-restore-content-audit.md).

## PR-01: copias revisadas y reinicio

Casos: exportación, revisión y restauración de la misma copia, recibo erróneo sin publicación, destino con otro archivo, conservación del origen y cuarentena. La prueba con procesos reales comprueba el historial y la configuración después del reinicio. [Comandos y límites](docs/adr/095-reviewed-fixture-snapshots.md).

## PR-01: modelos instalados y referencias a archivos

Pruebas con pesos GGUF sintéticos, adjuntos reales y un manifiesto gestionado. Comprueban paginación, reopen, exclusión de modelos sin pesos vinculados, rechazo de ámbito ajeno, revocación y rechazo de raíz o revisión distinta. El smoke Linux mira sólo metadatos. [Reproducción](docs/adr/094-persisted-model-and-file-inventory.md).

## PR-01: preferencias globales y por proyecto

SQLx comprueba lectura tras reiniciar, precedencia, aislamiento, ámbitos retirados y rollback del primer cambio si falla el segundo. La CLI verifica que un idioma inválido no guarda el tema y que quitar el tema del proyecto no borra el idioma. [Reproducción](docs/adr/093-owner-preference-snapshots.md).

## PR-01: guardado y recuperación de sesiones de proveedores

La prueba SQLx guarda dos referencias, reabre el almacén, pagina y comprueba el reenvío exacto sin reescritura. Verifica el rechazo por propietario ajeno, cierre, caducidad, revisión nueva y cambio de época. El smoke de Linux inspecciona el estado sin imprimir referencias sensibles. [Comandos](docs/adr/092-saved-provider-sessions.md).

## PR-01: conversaciones y mensajes (v43)

La prueba de CLI Linux guarda un chat con título, lo renombra, reenvía un mensaje sin duplicarlo, rechaza un reenvío con otro rol y comprueba el borrado. SQLx comprueba lectura tras reapertura, transacción de alta, rechazo de otros propietarios, borrado de las filas de título y texto y migración desde una v42 poblada. Ver [reproducción](docs/adr/091-conversation-title-replay.md).

## PR-01: catálogo persistente de proyectos (v42)

El caso real de CLI Linux crea y renombra un proyecto, vuelve a leerlo en
otro proceso y exige confirmación para retirarlo. Las pruebas SQLx
comprueban aislamiento por propietario, bloqueo si hay conversaciones
vivas, conservación del nombre y referencias al retirar, catálogo v41
poblado tras el upgrade y rollback si falla el último trigger v42.
La matriz vuelve a ejecutar las migraciones desde cada versión v1–v41.
[Comandos y límites](docs/adr/090-project-display-name.md).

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
en Windows y Ubuntu; ambos pasaron en [el commit de bootstrap](https://github.com/B4lla/RustOllama/actions/runs/48624006595).
El CI general seguía rojo por formato global. El incremento de arranque no
incluía catálogo, conversaciones, backup cifrado ni ACL de Windows.

## Evidencia histórica (antes de este incremento)


Desarrollo sin ejecución. v41 añade cuotas y recibos, preflight físico, candidatos de retención y protocolo de GC manual limitado a huérfanos nunca registrados, con recuperación de intentos inciertos. Ocho tests nuevos escritos (siete contratos y rollback); fixtures y matriz legacy actualizados. Ninguna ejecución de Rust, SQLite, Python, CI, fmt, clippy o build; revisión estática parcial, no aceptación. Sin nuevas dependencias (fs2 existente). Inventario estático: 129 tablas, 41 migraciones, cinco tablas/tres views/un índice/22 triggers nuevos. Lockfile, SHA256SUMS y reconciliación PR #2/#4 pendientes. Evidencia anterior conservada en docs/evidence/f03-cas-quota-retention/validation-0.0.86.md. Ver ADR-089.

## Incremento F01: cola y reloj reconciliados

Base: `fa440f9b269545e2cdca64b42f0c46f78327d5f7` (0.0.87/v41). Ocho pruebas escritas; Rust y CI no ejecutados. Para el alcance, los casos y los comandos, ver `docs/evidence/f01-maintenance-reconciliation/closure.md`. El manifiesto se actualiza sólo para archivos del incremento; la comprobación global del árbol sigue pendiente.

## F01: recuperación exacta del check fijo

`python3 scripts/validation/f01_exact_check_recovery.py -v`: 5/5 sobre SQLite 3.53.1 en memoria. Tres pruebas Rust escritas, no ejecutadas. Sin cambios de migraciones ni dependencias. Ver `docs/evidence/f01-exact-recovery/closure.md`.
