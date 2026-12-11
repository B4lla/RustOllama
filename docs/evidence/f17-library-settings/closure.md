# F03/F17 — Settings de bibliotecas y volumen

D19/D27/D28. Fragmento SQL staged, no migración numerada ni runtime schema install. Owner por local_owner/linux_uid, revision CAS, review de binding opaco library/volume/locator y quota max_store/min_free/inventory, enabled. Sin defaults inventados ni path arbitrario; no portable import. Binding inmutable, max candidato 64 bibliotecas, una por volumen/locator y owner hasta coordinación reservas compartidas; disabled no libera registro ni borra nada. Checks SQL y Rust, confirmación exacta y revalidación de host antes de apply. No ACL, resolución real de paths, identidad OS de volumen, cambio de política de jobs activos ni adapter model-store. El host debe verificar binding, mapear campos a volume_quota::Policy, rechazar disabled y serializar cambios. Aislamiento no autenticado por uid de llamada; host debe autenticar. Coordinar con PR #1 owner lifecycle, CAS general, backup/restore y schema allowlists. No nueva dependencia.

Tres pruebas Rust escritas, no ejecutadas; fixture instala fragmento únicamente en DB temporal.
```sh
cargo test --locked -p ai-persistence library_settings
```

Preparación de traslado físico implementada en model-store relocation: copia no destructiva verificada, no modifica binding inmutable. El host debe coordinar consumidores, DB y switch autoritativo antes de usar destino; no se autoriza doble biblioteca activa ni se libera origen.

## Adaptador de biblioteca en daemon

Feature model-marketplace añade dependencia interna opcional ai-model-store, sin nuevo crate externo. Store::open_existing no inicializa paths ni locks ausentes; model_library_for_owner comprueba UID y owner. Host resolver debe verificar volumen/locator/directorio/identidad y mantener fence de consumidores y reservas. Library open/recheck/inventory/assess conecta cuotas guardadas a CAS; PolicyReview registra/actualiza binding existente e inmutable bajo lock y quiescencia, rechaza habilitar si excede cuota. No usa rutas de IPC/modelo, no crea nueva biblioteca física, no cambia ubicación ni inicia runtime. Resolver OS autoritativo y migración #1 pendientes. Cargo.lock ya estaba desalineado por integración #18 y el nuevo enlace interno requiere regeneración coordinada; no se modifica a mano ni se ejecuta Cargo por alcance de desarrollo.
