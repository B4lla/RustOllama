# F17 D30 — recuperación de descargas

Gate de sesión por checkpoint, un intento activo, máximo tres reintentos después del inicial, sólo timeout reqwest y HTTP 408/429/502/503/504 observados antes de append. No retry de errores TLS/conexión genéricos, autorización, rango, ETag, cancelación, cuota, filesystem o checkpoint incierto. Backoff candidato 500/1000/2000 ms + jitter 0–249 ms derivado de nonce fresco host; Retry-After delta-seconds hasta 120 s, rechazo fecha/duplicados/malformado o superior. Host agenda nueva llamada después de deadline, no polling/sleep interno ni red en background. Cada intento lleva nonce/huella distintos, reinicia en origen (no URL CDN caducada), DNS/Ask/peer por salto; redirect conserva intento, sólo append positivo avanza gate. Gate en memoria, no garantía durable entre reinicios ni contra host malicioso; host mantiene sesión, autoridad y reloj monotónico, pausa/reapertura explícita tras terminal. Si DNS falla o se abandona una cadena, abandon consume Hop y detiene gate; pérdida de Hop exige reconciliación/reapertura, nunca replay. No retries automáticos en adapter legacy.

RestartReview explícito sobre owner/job/checkpoint/generation/nonce/TTL; no reset automático por 200/416/ETag. Confirma pérdida exacta de bytes del parcial, actualiza checkpoint vacío antes de truncar/sync; fallo tras escritura exige reopen y recuperación existente. No borra manifests/blobs/tags, no cambia origen, no libera reserva total ni autoriza red. Nueva generación persistida invalida rangos previos al reiniciar y reabrir; host invalida permisos al reabrir. No garantizar durabilidad de Windows ante power-loss. Seis pruebas Rust nuevas escritas, no ejecutadas; pendiente fixtures HTTP reales y scheduler/daemon, retry durable, auth y validación de integración.

```sh
cargo test --locked -p ai-model-store --test download --features download-http-lab
cargo test --locked -p ai-model-store --lib --features download-http-lab
cargo test --locked -p ai-model-store --test upstream --features download-http-lab
```

## Inventario y generación durable

Checkpoint v1 añade generation opcional con default 0 (lectura legacy), aumenta en restart antes de truncar y liga cada Range y RestartReview; no evita rollback malicioso de filesystem. pending_downloads devuelve lista acotada owner-bound, bytes reservados/físicos lógicos, estado de parcial, generación y fingerprint sin URL, ETag o ruta; distingue cola vacía, incompleto, completo sin verificar, tail de crash y checkpoint vacío sin part. Rechaza archivos inesperados, cancelación, otro owner, tamaño incoherente; reopen también rechaza entradas inesperadas. No autoriza recuperación/descarte remoto ni prueba integridad del prefijo hasta open. Renew/discard bloquean intento en vuelo. Tres pruebas adicionales escritas, no ejecutadas; retry count sigue en memoria, scheduler durable pendiente.

## Retry durable y pausa explícita

Snapshot privado opcional en el checkpoint v1: estado, progreso exacto, nonce hashes acotados, contador y deadline. Antes de entregar el intento a red se persiste InFlight; al reabrir, InFlight se normaliza a Stopped sin replay. Waiting conserva presupuesto y espera; Stopped exige restart revisado (también a cero bytes). Sólo un append confirmado publica checkpoint nuevo con presupuesto limpio; un fallo de persistencia cerca la sesión. No guarda URLs ni credenciales adicionales. El reloj host debe ser comparable durante la espera; si retrocede el gate rechaza el intento. No es journal anti-rollback frente a un atacante del filesystem.

Pausa/resume explícitos por progreso/generación exactos, entre intentos; cambio de generación durable, sin truncar ni restablecer retry, reserva conservada y quota revisada al reanudar. Bloquea next/append mientras paused; inventario expone estado. Cancelación en vuelo sigue dependiendo de cancel/abandon; pausa no es scheduler ni permiso de red. Cinco pruebas escritas (tres gate, dos sesión), no ejecutadas; pendiente fixtures HTTP, runtime/daemon/UI y recuperación de energía en Windows.
