# F04b/F19c/F19d — protocolo y tests remotos

Desarrollo sin ejecución. 17 pruebas Rust nuevas escritas: manifest canónico, paths y secretos, delta/tombstones, receipts CAS scoped, gap/rescan, stage expiry/abort, lease/revocation, perfil/OS, stale al finalizar y tras nuevo head, exit cero sin tests, cancel/lost, output y binding.

```sh
cargo test --locked -p ai-workspace --test sync
cargo test --locked -p ai-workspace
cargo clippy --locked -p ai-workspace --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; los tests no verifican coherencia física de captura, autorización, CAS, transmisión, aislamiento, ejecución, recuperación ni rendimiento. No se conectó nodo ni se ejecutaron tests remotos. F19c/d siguen abiertas.

Endurecimiento: incarnation local monotónica del mirror incluida en stage/lease, no durable; abort/expiry/revoke mantienen stage incierta hasta reconciliación exacta de publicación y cleanup, ocultan head y bloquean nuevas etapas/pins. ResultView distingue head del mirror y head autoritativo suministrado por host; sin fuente actual conocida no certifica revisión. Tres pruebas adicionales escritas, no ejecutadas. El host debe autenticar y obtener la revisión autoritativa en el momento de consulta y reconciliar durablemente tras reinicio.

Incremento F19c: recepción binaria por blob y stage (chunks de hasta 64 KiB, offset, SHA-256 por chunk y completo, replay idéntico, reanudación en memoria, reset ante corrupción, revocación/expiry). Planificación de PatchBundle por comparación de tres manifests, sin escritura; conflictos edición/borrado y validación estructural. Siete pruebas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. No es CAS ni journal durable, transporte autenticado o aplicación física de parches; F19c continúa abierta.

F19c checkpoint físico: slot privado acotado (1 MiB + cabecera), lock cooperativo, prefijo y SHA-256, staging con sync y reemplazo atómico, recuperación explícita con nueva stage live del mismo scope/node epoch/revision/blob, sin restaurar permisos ni autoridad. Rechaza corrupción, regresión, otro scope, revocación y symlinks; limpieza explícita por binding. Seis tests escritos, no ejecutados. Sync de directorio Unix solamente; Windows ACL/durabilidad, crash real, cuotas de slots y reconciliación durable de Mirror/CAS siguen pendientes. No CAS duplicado ni nuevas dependencias/migraciones.

F19c materialización física: Snapshot temporal privado multi-root, fuente de blobs scoped como contrato (sin duplicar CAS de modelos), verificación de tamaño/SHA-256/UTF-8/line endings, modos Unix, creación exclusiva y sync de archivos/directorios, inventario exacto sin enlaces ni archivos extra; stage exige todos los recibos CAS y overlay copia independiente del head actual. No genera recibo de publicación ni lease, no sandbox, no retención ni journal de autoridad. Windows rechaza executable=true hasta definir equivalencia, ACL y durabilidad pendientes; directorios privados cooperativos, sin protección TOCTOU hostil. Seis pruebas Rust escritas, no ejecutadas; sin dependencias ni migraciones nuevas.

F19c overlay/patch: captura explícita tras parada de escritores y lease vigente, doble observación completa, reglas de exclusión por subárbol que no pueden ocultar archivos base, exclusiones por defecto, límites y no links, cambios add/update/remove con blobs nuevos solamente. Bundle ligado a lease/revisión y ámbito, preparación física de candidato en copia temporal con aprobación y head esperado, plan three-way file-level, sin escritura live ni publicación. Roots portables corregidas. Seis pruebas escritas, no ejecutadas; falta export autenticado, journal/CAS y CAS de head, lock/merge del workspace real, sandbox y aceptación. Doble observación no garantiza snapshot atómico frente a escritores hostiles; host debe verificar parada y autorización.
