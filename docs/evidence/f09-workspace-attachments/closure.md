# F09 — selección e indexación real de workspace

Feature opt-in workspace-attachments-lab usa la API existente ai-workspace, journal-lab y fts-lab. No se toca F04 ni persistencia primaria. Scope, identidad de raíz y revisión aportados por host autenticado; no derivar ACL de hash/path. Listado no recursivo de carpeta explícita con filtrado por hijo y omisiones, no implica lectura ni borrado. Captura explícita de archivos UTF-8 de hasta 1 MiB y lote hasta 16 MiB/128 archivos, allowlist text_attachments y validación de hash/bytes; formato binario, BOM y archivos vacíos no admitidos en este camino directo. Workspace::read puede leer hasta su propio techo y fallar si un corte no está en frontera UTF-8. No se leen binarios ni carpetas completas automáticamente.

Materialización local y lote FTS desde Draft/Reviewed consumido: mismas identidades, sólo LocalIndex, límite agregado, gate del journal, relectura y verificación exacta antes del efecto. Reconcile_scan sólo Dirty para los archivos seleccionados; transacción única, no retira archivos no seleccionados ni usa listado incompleto como FullRescan. Requiere fence de host durante toda la operación y callbacks ACL vigentes; no constituye autoridad real ni sandbox. Ai-workspace sigue limitado a raíces privadas quiescentes, no resuelve carreras OS. No enviar a proveedores. F01 CAS de PR #1 todavía no está en esta rama: no inventar sus APIs ni duplicar almacenamiento. Pendiente integración daemon/UI, CAS, clasificación y permisos auténticos, lectura binaria, selección recursiva explícita, recuperación de cobertura watcher y validación.

## Validación diferida

```sh
cargo test -p ai-context-engine --features workspace-attachments-lab --test workspace_attachments
cargo test -p ai-context-engine --all-features
```

Cinco pruebas escritas, no ejecutadas; fixtures reales de archivos, exclusiones, captura, journal y transacción FTS.
