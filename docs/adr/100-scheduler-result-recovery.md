# ADR-100 — F16: revisión y recuperación offline de resultados locales

Estado: laboratorio opt-in. RecoverySession abre checkpoint exacto sin Restore, rechaza control/coordinador y limita cambios a una lease ocupada de local-probe. Quarantine convierte Claimed/Running/CancelRequested en Unknown, sin liberar slot. Segunda revisión de Unknown exige resultado existente para AcceptResult, ausencia para Fail/Cancel y confirmación independiente de salida del árbol de procesos. Digest liga checkpoint anterior, resultado del cambio, lease, acción y digest de material; CAS y poisoned-before-await. No reintento ni replay. Se conserva intento y terminal; no se confunde resultado publicado con éxito reconciliado.

CLI result-status, result-export, recovery-preview y recovery-apply comparten locks del dispatcher. Identidad de archivo derivada del binding/lease/revisión anterior (compatibilidad ADR-099); verifica historial worker no-baseline, payload exacto, límites y uso reportado. Export sólo Succeeded, revisión SHA exacta, raíz privada externa no solapada, archivo nuevo sin overwrite. No texto en stdout; material plaintext. Digest detecta cambios entre revisiones, no autentica al productor ni prueba integridad histórica contra un escritor hostil. No modifica datos reales. Confirmación --confirm-worker-exited es declaración del operador, no prueba de fencing físico. No se mata proceso por PID, no se automatiza liberación. Si material corrupto/ambiguo, falla cerrado y requiere revisión fuera de CLI.

Tres pruebas escritas (dos SQLite + una del CLI), no ejecutadas:
- cargo test -p ai-agent-core --features scheduler-lab-operator --test scheduler_recovery
- cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe

Se marcan subtareas de consulta/exportación y reconciliación offline en PR. Sigue abierto el dispatcher/daemon de producto, fencing físico, cancelación de procesos, soporte Windows de notificaciones, cifrado, ACL, retención y compilación/lockfile. No nuevas dependencias, migraciones SQL ni cambios a otras PR.
