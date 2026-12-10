# F17 — paquetes propios firmados y staging verificable

D133/D139. Feature opt-in signed-package-lab, ed25519-dalek =2.2.0 (std, sin batch ni legacy compatibility). Referencias: https://docs.rs/ed25519-dalek/2.2.0/ed25519_dalek/struct.VerifyingKey.html y https://docs.rs/crate/ed25519-dalek/2.2.0 . Lockfile/MSRV/advisories/compilación pendientes. No implementación criptográfica propia.

Manifiesto candidato v1 JSON canónico (serde struct, sin campos extra, duplicados ni representaciones alternativas), SHA-256 de bytes canónicos como manifest_sha256; firma Ed25519 estricta sobre dominio y longitud + bytes. Liga publisher/connector/release/licencia, hash/bytes, plataforma, permisos y ventana. Formato RawStdio de un único blob inerte, sin args, scripts, extracción, dependencias, resolución de paquetes ni autoexec. No pretende ser formato oficial MCP Registry ni firma universal de terceros.

TrustBook aislado por scope e incarnation host, revisión monotónica, TTL, preview completo y Ask Credential específico, claves Ed25519 revisadas por host restringidas a publisher+connector, rechazo weak key, claves retiradas no reenrolables en esta instancia. Cap candidato 256 claves y 256 tombstones; no TOFU. Sin persistencia, autenticación de origen de clave, rotación durable o autoridad OS; no confundir revisión con firma de la lista de confianza.

Verified no construible externamente, genera evidencia de catálogo y conecta staging existente con revalidación de trust/entry y reloj host. Rehash exacto antes de entrega a journal. prepare_signed liga permisos de manifiesto y evidencia criptográfica al fingerprint de journal; no realiza commit SQLite, activación o spawn. La ruta legacy de booleanos permanece como laboratorio y no es verificación de firma; host de producto debe elegir exclusivamente ruta fuerte. La revocación de clave invalida recibos de esta revisión, no termina procesos externos. El entorno de staging exige root privado y escritor confiable; no garantiza ACL Windows ni TOCTOU hostil. No acredita sandbox ni seguridad del binario firmado.

Seis pruebas Rust escritas, no ejecutadas; firma real de fixture, tamper, cambio de plataforma, canonical JSON, key retiro/epoch, stage+journal y permisos. Sin red ni instalación ejecutable.
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --features signed-package-lab --test signed_package
cargo test --locked -p ai-tool-broker --test connector_artifact
cargo clippy --locked -p ai-tool-broker --all-targets --features signed-package-lab -- -D warnings
```

## Proyección de instalación firmada

El manifiesto liga también protocolo MCP y lista exacta de capabilities (declaraciones, no permisos). Verified registra instante de verificación, impide retroceso anterior a ese instante; StageReview liga expiración a cada comprobación de staging. Receipt journal incluye fingerprint exacto de Change y evidencia firmada; la vía Catalog::apply_signed revalida bytes/trust, permisos y journal antes de proyección metadata-only, y rechaza el receipt legacy booleano. Persistencia real sigue pendiente de PR #1; no rollback automático si falla proyección. Dos pruebas más escritas (ocho acumuladas), no ejecutadas; receipts de prueba no son evidencia de journal real. APIs lab legacy siguen disponibles para fixtures; no usar como ruta de producto.
