# ADR-096 — F03/F19: autorización separada de archivos de proyecto

Estado: laboratorio opt-in. Grant v1 de modelos/manifests intacto, incluida serialización y digest. Grant v2 separado por dominio de hash, exige proyecto explícito y referencia exacta Attachment/Revision/Artifact no-manifest. Permite fichero vacío; no modelo ni manifest, ni workspace sin proyecto. No enumeración, permisos implícitos, cambio de scope ni selección por hash. Egress/ingress deben aprobar separadamente el ID del grant exacto con issue-file/approve-file y --confirm-file. La aprobación v1 y el Model DataLease del coordinador rechazan v2. Permisos de producto y autorización real del proyecto siguen siendo responsabilidad externa; el CLI es exclusivamente operador de confianza. Peer identity por mTLS/SPKI y raíz aprobada, provisión externa; no pairing automático.

Se reutilizan streaming, cuotas, verificación, ledger one-shot, ACK y reconciliación; preflight y lectura pasan a API general específica sin ampliar API legacy. Las restricciones de retiro, reservas y tombstones se mantienen. No reintento ni reintroducción de referencias eliminadas. No se toca F19 control ni otras PR, no migración ni dependencia nueva. Tres pruebas escritas, no ejecutadas.

Validación:
- cargo test --locked -p ai-model-store --features shared-cas-lab --test shared_general_replication
- cargo test --locked -p ai-node-agent --features cas-replication-cli --lib

Objetivo local de transferencia entre equipos implementado con aprobación manual de pares certificados y archivos de proyecto. No se acredita ejecución física, integración de producto, pairing automatizado, lease vivo de archivos, autorización de proyecto real ni autoridad distribuida. Scope de workspace sin proyecto no se habilita. No se transfirió ningún archivo real.
