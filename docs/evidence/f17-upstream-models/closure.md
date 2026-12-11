# F17 D29 — fuentes públicas de modelos

Hugging Face: búsqueda acotada primera página de 50, consulta restringida, metadata exacta por repo y SHA commit 40 hex, blobs=true, tamaño y SHA256 LFS de candidatos GGUF planos. Access unknown no se presenta como público. Privado/gated se rechaza al obtener detalle. Ollama: manifiesto Registry v2 explícito namespace/model/tag, digest de bytes del manifiesto, config y capas sha256, promoción conservadora sólo con una capa modelo sin capas extra salvo licencia. No inferir licencia, arquitectura, quant, capacidades, single-file o compatibilidad por nombre; host revisa. No soporte de shards/mmproj/adapters/templates o modelos remotos gated. Sin enumeración global ni scraping. Fuentes: https://huggingface.co/docs/huggingface_hub/en/package_reference/hf_api ; https://github.com/ollama/ollama/blob/main/manifest/paths.go ; https://github.com/ollama/ollama/blob/main/manifest/manifest.go . Perfil de Ollama Registry legado candidato, compatibilidad real no validada.

Plan owner/query/fingerprint/TTL candidato <=24 h, ETag condicional, 304 sólo con snapshot previo exacto y vacío; proyección en memoria sin raw JSON ni secretos. Candidato revisado exporta registro v1 único para merge explícito en catálogo existente, no concede descarga, no URL de blobs derivada; procedencia es evidencia host no firma. Feature download-http-lab reutilizada: HTTPS GET autorizado, DNS separado, pin IPv4, no proxy/redirect/auth, cap 512 KiB, timeout y cancelación, no auto retry. No red real ni compatibilidad confirmada. HF/Ollama artifact redirects/CDN y auth específicos, paginación, persistencia de snapshot/ETag, merge incremental, UI/daemon pendientes. Cinco pruebas escritas no ejecutadas.

```sh
cargo test --locked -p ai-model-store --test upstream --features download-http-lab
```

## Cache y merge

Proyección serializable canónica acotada a 512 KiB, owner y digest externo, query/payload estructuralmente revalidados, TTL y ETag. Restore offline sin promoción hasta 200/304 de transporte fresco sobre plan exacto. No raw JSON ni confianza persistida; guardado de bytes/huella en cache host todavía pendiente. Catalog::merge_upstream CAS conserva registros previos y marks, rechaza colisión de misma key con digest distinto, TTL común conservador mínimo y ningún retiro por ausentes. No extiende TTL de entradas antiguas; renovación completa de catálogo sigue explícita. Dos pruebas más escritas, no ejecutadas; sin prueba real de red.

## CLI de consultas públicas upstream

`model-store-probe hf-search`, `hf-revision` (commit exacto) y `ollama-manifest` (namespace/model/tag) enlazan Plan/RemotePolicy/upstream_http y muestran únicamente la proyección tipada con SHA de snapshot/fuente y caducidad. Feature download-http-lab opt-in, terminal interactiva y Ask separado para DNS y GET con TTL, dominio fijo, sin proxy/redirect/retry/credenciales, Ctrl-C durante I/O. Identidad CLI sólo namespace metadata, no UID/CAS autorizado; ninguna promoción, descarga, firma ni compatibilidad inferida. No se consultaron proveedores ni se ejecutaron pruebas/compilación en este incremento.
