# ADR — F19a/F20: mTLS dedicado al relay RPC

Estado: candidato opt-in escrito, no compilado ni aceptado.
Rustls TLS1.3 + Tokio-rustls, CA privada + client auth + hostname + pins
SHA-256 SPKI exactos por rol, ALPN separado, no 0-RTT/resumption.
No usar custom verifier permisivo. Scope digest de fence/reserva/grant/
ruta/pins, frame fijo y exporter ligado a conexión; stream privado y
Permit consumido sólo en relay exacto. Issuer en memoria con fence/grant
consumidos y cap; no sustituye autoridad durable. Timeout/revocación
desde handshake hasta relay; mismo deadline absoluto. Flush por chunk.
Host autoriza y suministra socket/ruta/credenciales; no abrir listener,
no modificar firewall, no presumir identidad local. No claim de
autenticación de plano de control, seguridad RPC upstream ni cleanup.
Versiones directas opcionales fijadas, rcgen sólo tests; lockfile/MSRV/
advisory/audit pendientes. 12 pruebas escritas no ejecutadas. D151,
D157,D161,D165 abiertas. Ver docs/rpc-mtls-lab.md.
