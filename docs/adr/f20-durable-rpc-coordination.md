# F20 — Coordinación RPC durable y recuperación sin replay

## Decisión

Mantener el supervisor puro y usar el mismo contrato para un host opt-in,
`rpc-journal`. Una ejecución por directorio privado, lease exclusivo, revisión
durable y snapshot acotado con versión y suma SHA-256. Sólo se entrega un
arranque tras fsync, publicación atómica en el mismo filesystem y sync del
directorio. Un fallo de publicación impide emitir nuevas órdenes desde esa
instancia. Un lector offline no toma control ni cambia estado.

Para un resultado de lanzamiento incierto, el host deja de enviar arranques,
registra el aborto y solicita stop a todos, incluidos participantes con recursos
asignados pero sin arranque enviado. Reabrir una ejecución no terminal fuerza
stop y reconciliación; no reenvía Start ni reanuda generación o KV. Sólo evidencia
positiva exactamente vinculada cierra cada participante. La fase terminal ya
escrita se preserva. El recibo provisional no sustituye evidencia física.

## Límites

El adaptador admite Unix con directorio dedicado privado, no symlink, y un
filesystem local con rename/sync y locks fiables. Windows queda bloqueado
por ACL y evidencia de durabilidad, no por una supuesta compatibilidad.
No promete protección frente a manipulación por el mismo usuario, ni frente
a copias/restauraciones antiguas, ni autenticación: checksum detecta corrupción,
no falsificación. No incluye credenciales, prompts ni tensores. El host conserva
la responsabilidad por autenticación, reserva, revocación, cercado remoto y
reconciliación de procesos; una respuesta del adaptador no acredita ejecución.
No activa red, llama.cpp ni hardware. D160–D168 y gates F00c/F02/F18/F19/F19a/F21
se mantienen. No se fija versión de upstream por inferencia.
