# F19a/F20 — túnel mTLS de datos opt-in

`ai-runtime-llamacpp::rpc_mtls` (feature `rpc-mtls`) es un candidato
aislado para D151/D157/D161/D165, no habilitado en el daemon. Usa Rustls
TLS1.3 con provider ring explícito y Tokio. Versiones directas fijadas
rustls 0.23.48, tokio-rustls 0.26.6; sha2 ya está en workspace. rcgen
0.13.2 genera sólo certificados efímeros en tests; 0.13.3 fue retirada del
índice. El lockfile está resuelto con Rust 1.85.1 y los tests Rust en Linux
se ejecutaron; no sustituyen auditoría de licencias/advisories ni pruebas
en LAN. Se mantiene el provider clásico ring en este perfil experimental.

## Frontera de confianza

- Host suministra CA privada de datos (no raíces del sistema), cadena
  y clave privada desde su vault; no hay CA/clave real creada ni persistida.
  Rustls valida cadena, vigencia, EKU y nombre servidor, exige certificado
  de cliente. Después verifica SHA-256 de DER SPKI del peer exacto contra
  ACL de datos, no hash de leaf ni una identidad self-reported. No
  aceptar certificados no autorizados sólo por estar emitidos por CA.
- TLS1.3 únicamente, ALPN `rust-ai-rpc-data/1`, sin early data ni
  resumption, no custom verifier que salte validación, no key log.
  Roles fijos cliente/coordinador y servidor/worker. CA/credenciales
  de datos deben estar aisladas del control; el host verifica esa política.
- Socket TCP ya conectado/aceptado por host confiable; comprueba ambos
  endpoints exactos. No hay connect a LAN ni listener en este módulo.
  No prueba NIC, firewall, aislamiento ni propiedad de proceso loopback.
- Issuer en memoria consume exactamente worker fence y data grant
  (incluso si handshake falla o permit se abandona). Cap 4096, no
  evicción. Un issuer por autoridad de host; reconstruirlo no evita
  replay tras reinicio. No crear nuevas instancias para eludir permisos.
  Vincular durablemente con F19/F20 scheduler y revocaciones antes de producto.

## Protocolo y ejecución

Ambos lados conocen previamente el mismo worker fence, reservation y
grant, ruta y revisión de aislamiento; cada uno conoce pins propios y
remotos. SHA-256 con dominio/version, enteros big-endian y digests fijos,
pins ordenados por rol. Frame fijo 41 bytes (magic 8, rol 1, digest 32).
Coordinador envía primero tras mTLS/pin; worker compara con autorización
local y sólo entonces responde. Se rechazan scope/rol incorrectos; no
hay payload que decida destino o permiso. Exporter TLS específico de
conexión/label/context y hash con dominio producen channel evidence
(no firma durable ni secreto raw persistido). El stream autenticado
permanece privado dentro de Tunnel, que consume Permit y ejecuta relay
worker/coordinator; no se puede sustituir por TCP crudo a través del
wrapper. No exponer el relay genérico anterior a entradas no confiables.

Handshake y negociación bajo el menor plazo (lease, duración, handshake
máx 30 s defensivo) y revocación oneshot; perder emisor cierra fail-closed.
El mismo receptor y deadline original pasan al relay. No hay renovación
en vuelo ni reconexión automática. Flush por chunk en relay para que
TLS AsyncWrite no retenga solicitudes esperando una lectura. Cuotas y
contadores de payload del relay no incluyen framing/overhead TLS.
Un tunnel finalizado no es evidencia de proceso detenido o memoria libre.

## Pruebas y gates

```sh
cargo generate-lockfile
cargo test --locked -p ai-runtime-llamacpp --features rpc-mtls --lib rpc_mtls
cargo test --locked -p ai-runtime-llamacpp --features rpc-mtls --lib rpc_relay
cargo clippy --locked -p ai-runtime-llamacpp --features rpc-mtls --all-targets -- -D warnings
```

12 pruebas escritas, no ejecutadas: pin/SPKI, scope/issuer, TLS real
sobre duplex y conexiones distintas, pin erróneo de cada extremo,
scope erróneo, CA desconocida y falta certificado cliente, revocación/
timeout, ruta incorrecta, TLS sobre TCP loopback + ambos relays.
No inferencia llama.cpp, pruebas sobre LAN o seguridad de producto.

Pendiente: integración PKI/pairing/CA/vault, ACL y epochs durables,
rotación y revocación/CRL, cert expiry durante sesión, listener y
conexiones autorizadas, interfaz/firewall/propiedad de proceso, revisión
de seguridad y pruebas hostiles, supervisor y reservas físicas, upstream
fijado, wire overhead y matriz de nodos. No habilitar hasta F19a/F20 gates.

## Referencias API consultadas

- https://docs.rs/crate/rustls/0.23.48
- https://docs.rs/crate/tokio-rustls/0.26.6
- https://docs.rs/rustls/latest/rustls/server/struct.WebPkiClientVerifier.html
- https://docs.rs/rustls/latest/rustls/server/struct.ParsedCertificate.html
- https://docs.rs/rustls/latest/rustls/server/struct.ServerConfig.html
- https://docs.rs/rustls/latest/rustls/client/struct.Resumption.html
- https://docs.rs/crate/rcgen/0.13.2
