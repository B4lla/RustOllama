# ADR-107 — F16: vault de mensajes y claves del sistema

Vault de mensajes opt-in, XChaCha20-Poly1305 nonce OS, AAD scope/job/revision/prompt/policy/target/context exacto, envelope RSPRM001. Mantiene ID de revisión anterior y sufijo .sealed, marcador inmutable message-vault.v1 liga raíz, scope y SHA de clave aleatoria. Init sólo raíz vacía, sin migración, sin overwrite ni fallback plaintext. Publicación de material antes de CAS; Start durable antes de exponer texto al ejecutor. Verificación de material en Claim/Start y recuperación. Zeroizing para clave, material serializado y texto resuelto; no garantiza limpieza de todas las copias ni protección de memoria/swap, prompt original en archivo del operador, hash de prompt en checkpoint puede revelar valores de baja entropía. El modo legado sigue opt-in por omisión de claves.

Comandos message-vault-init, sealed-message-apply, sealed-message-verify y keyring-key-create. Config opcional message_key (mismo esquema path/sha256 que result_key); exige resultado sellado con SHA distinto para evitar almacenar prompt indirectamente en resultados plaintext y separar usos. Dos claves aleatorias separadas. Aprobación SHA config cubre referencias. Soporte keyring:<32 hex> como path/KEY_REF para ambos vaults con feature scheduler-lab-os-keyring (Windows Credential Manager y Linux Secret Service nativos, sin backend mock). Genera ID aleatorio, comprueba NoEntry, set_secret y lectura de vuelta, no imprime secreto, no overwrite intencional; no transacción no-clobber atómica del backend, no rotación ni borrado, no fallback a archivo si keyring falla. Requiere sesión/servicio desbloqueado; no credenciales de proveedor. No cambia keyring de producto. Los archivos de clave siguen soportados con directorios privados separados. No se han creado claves reales.

Corrección de observación de autenticación de resultado: sólo true si material presente y AEAD verificada. Se omiten ancestros sin raíz (prefijo de unidad Windows) al verificar rutas; no sustituye ACL ni pruebas de rutas Windows. Dos pruebas escritas de material cifrado y Start durable, no ejecutadas.

Validación:
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_messages
- cargo test -p ai-agent-core --features scheduler-lab-os-keyring --lib
- cargo run -p ai-agent-core --features scheduler-lab-os-keyring --bin scheduler-probe -- --help

No nuevas versiones externas: reutiliza keyring fijado en workspace como dependencia opcional por plataforma. Sin SQL nuevo. Queda producto: broker/worker autenticado, proveedores y fencing físico, IPC, rotación y política de retención/backup de claves, validación/compilación/lockfile. No se ejecutó keyring ni modelo.
