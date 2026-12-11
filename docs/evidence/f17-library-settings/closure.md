# F03/F17 — Settings de bibliotecas y volumen

D19/D27/D28. Fragmento SQL staged, no migración numerada ni runtime schema install. Owner por local_owner/linux_uid, revision CAS, review de binding opaco library/volume/locator y quota max_store/min_free/inventory, enabled. Sin defaults inventados ni path arbitrario; no portable import. Binding inmutable, max candidato 64 bibliotecas, una por volumen/locator y owner hasta coordinación reservas compartidas; disabled no libera registro ni borra nada. Checks SQL y Rust, confirmación exacta y revalidación de host antes de apply. No ACL, resolución real de paths, identidad OS de volumen, cambio de política de jobs activos ni adapter model-store. El host debe verificar binding, mapear campos a volume_quota::Policy, rechazar disabled y serializar cambios. Aislamiento no autenticado por uid de llamada; host debe autenticar. Coordinar con PR #1 owner lifecycle, CAS general, backup/restore y schema allowlists. No nueva dependencia.

Tres pruebas Rust escritas, no ejecutadas; fixture instala fragmento únicamente en DB temporal.
```sh
cargo test --locked -p ai-persistence library_settings
```

Preparación de traslado físico implementada en model-store relocation: copia no destructiva verificada, no modifica binding inmutable. El host debe coordinar consumidores, DB y switch autoritativo antes de usar destino; no se autoriza doble biblioteca activa ni se libera origen.
