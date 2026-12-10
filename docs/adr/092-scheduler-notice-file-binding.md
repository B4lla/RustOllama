# ADR-092 — F16: vinculación física local del consumidor

Estado: laboratorio Linux opt-in. ADR-091.

Al crear el journal se registra binding.v1 (modo 0600, create_new, sync del archivo y directorio), UID y dev/inode de los archivos fuente y journal. Reapertura exige coincidencia exacta y verifica de nuevo después de abrir SQLite. Una copia, reemplazo, restauración a otro inode o falta del sidecar bloquea operaciones; no se recrea ni se repara automáticamente. Un init parcial conserva archivos para inspección, sin borrado automático. Este mecanismo complementa las anclas de generación de ADR-089, no prueba identidad criptográfica, protección frente a reutilización de inode ni TOCTOU hostil. No acredita ACL fuera del límite UID ni autenticidad. No habilita restores ni reemplaza política de backups.

Dos pruebas adicionales escritas: reemplazo de ambos archivos y recorrido de fixture persistente init/status/receipts sin modificar la generación fuente. No ejecutadas. Comando: cargo test --locked -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab. Sin dependencias ni migraciones adicionales. Windows/IPC/servicio y validación física pendientes.
