# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F04b/F19c/F19d sync protocol y remote tests: 17 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Manifest/revision y mirror lógico, receipts sintéticos y test job sin proceso. No CAS, FS, red, sandbox, ejecución ni evidencia física. Ver `docs/evidence/f19c-d-workspace-sync-tests/closure.md`.

Endurecimiento: incarnation local monotónica del mirror incluida en stage/lease, no durable; abort/expiry/revoke mantienen stage incierta hasta reconciliación exacta de publicación y cleanup, ocultan head y bloquean nuevas etapas/pins. ResultView distingue head del mirror y head autoritativo suministrado por host; sin fuente actual conocida no certifica revisión. Tres pruebas adicionales escritas, no ejecutadas. El host debe autenticar y obtener la revisión autoritativa en el momento de consulta y reconciliar durablemente tras reinicio.

F19b RemoteRunner: 14 pruebas Rust adicionales escritas, no ejecutadas; 31 acumuladas en PR #14. Cuatro dependencias internas de workspace, sin paquetes externos/migraciones; Cargo.lock pendiente. Integra Harness, supervisor, control y mirror, sin procesos/modelo/transporte real. Ver `docs/evidence/f19b-remote-runner/closure.md`.

Endurecimiento F19b: prepare_completion verifica resultado del Harness y autoridad/reserva activa antes de parada, conserva digest/proceso/evidencia/usage; finish exige cleanup de ese proceso y pin/reserva/efectos sin requerir reserva aún activa. Pérdida, vencimiento o cancelación invalidan completion incluso durante teardown; resultado tardío no acredita éxito. Artefactos de herramientas retienen hash de request/result, bytes y evidence, cap 8 MiB total. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de verificar permiso vivo entre efectos, identidad, materialización, redacción y release físico.

Incremento F19c: recepción binaria por blob y stage (chunks de hasta 64 KiB, offset, SHA-256 por chunk y completo, replay idéntico, reanudación en memoria, reset ante corrupción, revocación/expiry). Planificación de PatchBundle por comparación de tres manifests, sin escritura; conflictos edición/borrado y validación estructural. Siete pruebas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. No es CAS ni journal durable, transporte autenticado o aplicación física de parches; F19c continúa abierta.

F19c checkpoint físico: slot privado acotado (1 MiB + cabecera), lock cooperativo, prefijo y SHA-256, staging con sync y reemplazo atómico, recuperación explícita con nueva stage live del mismo scope/node epoch/revision/blob, sin restaurar permisos ni autoridad. Rechaza corrupción, regresión, otro scope, revocación y symlinks; limpieza explícita por binding. Seis tests escritos, no ejecutados. Sync de directorio Unix solamente; Windows ACL/durabilidad, crash real, cuotas de slots y reconciliación durable de Mirror/CAS siguen pendientes. No CAS duplicado ni nuevas dependencias/migraciones.

F19c materialización física: Snapshot temporal privado multi-root, fuente de blobs scoped como contrato (sin duplicar CAS de modelos), verificación de tamaño/SHA-256/UTF-8/line endings, modos Unix, creación exclusiva y sync de archivos/directorios, inventario exacto sin enlaces ni archivos extra; stage exige todos los recibos CAS y overlay copia independiente del head actual. No genera recibo de publicación ni lease, no sandbox, no retención ni journal de autoridad. Windows rechaza executable=true hasta definir equivalencia, ACL y durabilidad pendientes; directorios privados cooperativos, sin protección TOCTOU hostil. Seis pruebas Rust escritas, no ejecutadas; sin dependencias ni migraciones nuevas.

F19c overlay/patch: captura explícita tras parada de escritores y lease vigente, doble observación completa, reglas de exclusión por subárbol que no pueden ocultar archivos base, exclusiones por defecto, límites y no links, cambios add/update/remove con blobs nuevos solamente. Bundle ligado a lease/revisión y ámbito, preparación física de candidato en copia temporal con aprobación y head esperado, plan three-way file-level, sin escritura live ni publicación. Roots portables corregidas. Seis pruebas escritas, no ejecutadas; falta export autenticado, journal/CAS y CAS de head, lock/merge del workspace real, sandbox y aceptación. Doble observación no garantiza snapshot atómico frente a escritores hostiles; host debe verificar parada y autorización.
