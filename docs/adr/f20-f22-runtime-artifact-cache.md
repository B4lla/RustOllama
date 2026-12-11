# ADR — F20/F22: caché local de artefactos opacos

Estado: implementación de laboratorio, no aceptación. D163/D181 abiertas.
Separar namespaces RPC tensor y OpenVINO compilado de GGUF/CAS, root por
scope y nodo, claves canónicas versionadas de digests exactos. Guardar header
y payload juntos, SHA-256 completo antes de reutilizar, no clobber, TTL y
cuotas explícitos, sin auto-delete. Lock exclusivo cooperante y lector
prestado para no liberar mientras se consume; no lease externo ni persistencia
de supervisor. Stages de crash requieren revisión por hash y descarte explícito.
No sandbox/ACL verificada, no autenticación de productor ni integración con SDK.
Reusar dependencias workspace sha2/fs2/tempfile, nuevas aristas Cargo; lockfile
y pruebas pendientes. 13 pruebas escritas sin ejecutar, una Unix.
Ver docs/runtime-artifact-cache-lab.md.
