# ADR-095 — F03/F19: consumidor LAN one-shot de replicación CAS

Estado: laboratorio opt-in. Se mantiene la frontera de ADR-086/087: sólo modelo/manifest explícito, no adjuntos genéricos, no ampliación de permisos. Binario separado cas-replication-probe (feature cas-replication-cli). Operaciones identity/issue/inspect/state/uncertain/approve/revoke/preflight/send/receive/review/reconcile. Certificados DER y clave local PKCS#8 provisionados fuera del programa; sin emisión CA, pairing ni export de clave. Sólo un certificado leaf y CA explícita; ACL Windows requiere revisión externa. La aprobación manual no prueba lease vivo del coordinador, queda fuera de servicio de producto.

Escucha one-shot en IP/puerto exacto del grant aprobado, no wildcard; espera acotada a expiración (100 ms entre comprobaciones); rechaza peer IP ajeno y no reintenta. Cliente conecta sólo IP/puerto aprobado, timeout máximo 10 s y verifica IP local seleccionada por SO. El transporte existente revalida mTLS/ALPN/SPKI, lease temporal, framing, hash, consumo durable antes de efecto y ACK posterior. Preflight de destino y cuota antes de conexión, verificación fuente antes de escuchar. Un error posterior a consumo exige revisión; no replay. No se afirma durabilidad física remota por ACK. Grant y review se comparan por digest; dos aprobaciones independientes. No se ejecutan sockets reales ni se crea ninguna credencial.

Tres tests escritos (uno Unix-only), no ejecutados. Validar:
- cargo test --locked -p ai-node-agent --features cas-replication-cli --lib
- cargo run --locked -p ai-node-agent --features cas-replication-cli --bin cas-replication-probe -- --help

El recorrido de transferencia de modelos/manifests dispone de consumidor ejecutable; el check genérico de transferir archivos entre equipos sigue abierto hasta política de adjuntos y autorización apropiada, provisión/identidad y validación de integración. No depende de cambios paralelos de F19; no se modifica control ni daemon principal. Sin nueva dependencia externa ni migración.
