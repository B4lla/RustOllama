# F17 — despliegue aislado inerte y admisión de extensiones

Feature signed-package-lab existente. Deployment crea un directorio privado nuevo por scope/revision/activation/active version/package/nonce; no sobrescribe ni reutiliza un directorio. Revalida Ed25519/trust y journal Head activo, permisos firmados, aprobación Install y reloj; copia acotada del artefacto con SHA256, sync, 0600 Unix sin exec; no extrae, no instala dependencias, no scripts/shell/argv/env. Capsule rehash y comprueba contenido único antes de admisión. Windows ACL y handle fencing siguen responsabilidad host; no garantizar protección contra cambios de ruta por escritor hostil ni atomicidad de publicación; error puede dejar directorio inerte huérfano, sin limpieza recursiva. No rehidratación durable.

Launch requiere aprobación Execute distinta, exacta sobre capsule, trust, journal activation, permisos y perfil de aislamiento host verificado. Candidatos Windows AppContainer/VM o Linux LXC no privilegiado (Job Object no se acepta como sandbox); identidad dedicada, sin red/host mounts/secretos heredados, payload read-only, scratch privado, kill tree y límites exactos. Límites candidatos memoria <=2 GiB, CPU <=1000 millicores, output <=16 MiB, lifetime <=5 min y scratch <=256 MiB; review <=60 s. Isolation es evidencia suministrada por supervisor confiable, no verificación OS implementada. Fence admite sólo un intento por instancia, retiene requests consumidas, Starting/Running/Stopping/Uncertain y reconciliación por ausencia del árbol; no spawn/stdio ni grants por sí mismo. Host debe comprobar autoridad viva en cada uso, supervisar reloj, invalidación, kill/cleanup y persistencia de intentos; no permite reinicio después de incertidumbre sin comprobación real. No se toca PR #7/#8/#13/#21.

Pruebas escritas, no ejecutadas; pendiente integración supervisor OS, ACL/SID/UID, sandbox físico, leases/limits, journal real y aceptación adversarial. No nueva dependencia.
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --features signed-package-lab --test signed_package
```
