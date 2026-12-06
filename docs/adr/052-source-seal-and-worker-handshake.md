# ADR-052 — Fuente observada, publicación create-only y handshake del worker

Estado: implementación parcial de F01, sin ejecución ni cierre de gate. A1–A5 y PLAN.md intactos.

## Almacenamiento y restore

- Backup adquiere una lease no bloqueante del directorio destino además de la de la instancia. Restore adquiere lease destino y origen, rechaza mismo directorio canónico, prepara un candidato no publicado y conserva ambas leases hasta completar. El archivo cooperativo `instance.lock` persiste también en el directorio de backups. No es credencial ni garantía ante escritores no cooperantes. Si el otro directorio está ocupado, se falla sin esperar ni sobrescribir.
- Para un origen standalone de confianza, tomar huella SHA-256 streaming de la longitud inicial, contrastar identidad y metadatos antes/después (dev/inode/ctime en Unix, longitud y mtime también en Windows), rechazar compañeros SQLite. No realizar una copia raw adicional; `VACUUM INTO` materializa el candidato privado, donde se aplica la cuarentena existente y se comprueba integridad. Cerrar conexión de origen, recalcular y comparar huella, publicar sólo si coincide. No implica autenticación del linaje ni protección frente a mutaciones hostiles restauradas durante la lectura; requiere fixture offline y espacio suficiente. Dos lecturas completas y trabajo de hash síncrono: uso sólo offline, sin SLA o cuota.
- Después de `sync_all` del archivo y publicación sin sobrescritura, Linux sincroniza el padre. Si ese sync falla, `PublicationDurabilityUnknown` indica que el archivo ya fue publicado y debe inspeccionarse; no se elimina ni se reintenta reemplazándolo. Esto no prueba durabilidad física ni limpieza persistente del staging; otros OS no implementan sync de directorio. Pendientes: sidecars privados desde creación, ACL/TOCTOU, identificación de volumen, políticas de espacio, staging huérfano y evidencia de crash.

## Supervisor fijo

- Confirmación exacta `maintenance worker waiting for start` → S → apertura de almacenamiento bajo lease → `maintenance worker prepared` → R → recuperación/claim. Un único deadline de inicio en supervisor (10 s, valor defensivo anterior); worker espera separadamente S y R con timeout, se detiene ante EOF, bytes incorrectos o señal observada. Sin recuperación/claim antes de R. La apertura puede acceder a SQLite/WAL. Control interno, no credencial ni permiso de producto; sólo el worker fijo ya existente.
- Stdout del propio worker se drena durante la espera, cap defensivo 4096 bytes tras handshake; se reemite en éxito, errores en stderr y estado durable como autoridad. No es un logger genérico ni garantiza cancelación de un efecto ya iniciado. Gestión de árboles, huérfanos, identidad de binario, scheduler, autorización y límites OS siguen pendientes.

## Gate

D212–D247 abiertas. Compilación, pruebas Rust y fallos reales de almacenamiento/procesos quedan diferidos. No habilita backup cifrado ni ejecución genérica. Sin nuevas dependencias.
