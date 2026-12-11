# F09 — ciclo de reconciliación transaccional

D69/D71/D72. IndexDb::reconcile_scan conecta Batch (ahora ligado a scope) e inventario autorizado del host con el índice persistente. El host reserva un namespace lógico, mapea etiquetas relativas del watcher a namespace/relative y suministra cobertura completa FullRescan o Dirty con bytes de snapshots autorizados. No confundir escaneo parcial/fallido con ausencia. Se rechazan scope/hash/admisión/duplicados/etiquetas/cobertura incompatibles. Sólo se gestionan originales bajo el namespace reservado; adjuntos y otras fuentes permanecen. Derivados con hash de original obsoleto se retiran junto con texto/símbolos/embeddings, sin tocar otros originales. Un cambio de modalidad/chunking reindexa el mismo hash; los archivos sin cambios no avanzan revisión ni se reparsean. Se conserva el inventario relativo completo para ACK.

Preparación de chunks/símbolos e inserción compartidas con reemplazo directo. Transacción única por scan: retirar primero, comprobar capacidad final, insertar, comprobar cancelación y fence cooperativo de host, avanzar revisión una vez y commit. Ante fallo se descarta transacción. El host aporta still_current (vigencia de scan/grants); no es un lease autenticado ni garantiza revocación simultánea entre DBs. Session::acknowledge_applied usa receipt de commit y namespace, drena eventos y rechaza generación obsoleta. Si falla ACK, conservar cambio confirmado y repetir scan, no revertir ficticiamente. No se garantiza entrega de eventos del OS ni ausencia de race después de commit. No cambia esquema 3.

PR #1 a52f0d8 contiene read_attachment_content, read_cas_bytes, list_bound_retrieval_sources y read_indexed_text_chunk, junto con revocación y cuotas CAS; no duplicar sus migraciones. Integración real requiere adaptar PreferenceScope/WorkspaceSnapshot/uid a Scope, clasificación, lectura autorizada por handles, mapping de identidades y fence durable del daemon, una vez se integren las ramas. La caché no emite permisos, no abre archivos, no garantiza borrado seguro; no almacenar secretos. No se crea servicio autónomo, no se implementa todavía escaneo autenticado ni coordinación transaccional con la DB autoritativa. 

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --features fts-lab --test reconcile_scan
cargo test --locked -p ai-context-engine --features fts-lab,syntax-lab --test reconcile_scan
cargo test --locked -p ai-context-engine --all-features
cargo clippy --locked -p ai-context-engine --all-targets --all-features -- -D warnings
```
Siete pruebas nuevas escritas, no ejecutadas; incluye cobertura parcial, retiro de derivados, capacidad final, cancelación/fence, no-op y modo estructural. Pendiente integración y validación del host, locks, crash, watcher y CAS. No declarar F09 cerrada.
