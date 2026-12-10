# F17 D30 — recuperación de descargas

Gate de sesión por checkpoint, un intento activo, máximo tres reintentos después del inicial, sólo timeout reqwest y HTTP 408/429/502/503/504 observados antes de append. No retry de errores TLS/conexión genéricos, autorización, rango, ETag, cancelación, cuota, filesystem o checkpoint incierto. Backoff candidato 500/1000/2000 ms + jitter 0–249 ms derivado de nonce fresco host; Retry-After delta-seconds hasta 120 s, rechazo fecha/duplicados/malformado o superior. Host agenda nueva llamada después de deadline, no polling/sleep interno ni red en background. Cada intento lleva nonce/huella distintos, reinicia en origen (no URL CDN caducada), DNS/Ask/peer por salto; redirect conserva intento, sólo append positivo avanza gate. Gate en memoria, no garantía durable entre reinicios ni contra host malicioso; host mantiene sesión, autoridad y reloj monotónico, pausa/reapertura explícita tras terminal. Si DNS falla o se abandona una cadena, abandon consume Hop y detiene gate; pérdida de Hop exige reconciliación/reapertura, nunca replay. No retries automáticos en adapter legacy.

RestartReview explícito sobre owner/job/checkpoint/generation/nonce/TTL; no reset automático por 200/416/ETag. Confirma pérdida exacta de bytes del parcial, actualiza checkpoint vacío antes de truncar/sync; fallo tras escritura exige reopen y recuperación existente. No borra manifests/blobs/tags, no cambia origen, no libera reserva total ni autoriza red. Nueva generación invalida rangos previos en la sesión, sin persistir generación; host invalida permisos al reabrir. No garantizar durabilidad de Windows ante power-loss. Seis pruebas Rust nuevas escritas, no ejecutadas; pendiente fixtures HTTP reales y scheduler/daemon, retry durable, auth y validación de integración.

```sh
cargo test --locked -p ai-model-store --test download --features download-http-lab
cargo test --locked -p ai-model-store --lib --features download-http-lab
cargo test --locked -p ai-model-store --test upstream --features download-http-lab
```
