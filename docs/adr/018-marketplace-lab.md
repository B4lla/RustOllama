# ADR-018 — Marketplace y preferencias aisladas

Estado: provisional. F17 producto bloqueada por F03/F10/F12; F17a/F17b requieren además gates del plan.

Reutilizar `ai-tool-broker` y los descriptores/modos F10. El manager sólo conserva manifiestos revisados y observaciones de cuentas por conversación exacta. Las etiquetas iniciales no incluyen URLs ni operaciones. Identidad, epoch único, hashes, política y tiempo proceden del host confiable. Una actualización/rollback descarta conexiones, una observación fallida invalida la anterior, una revocación invalida referencias; no se reutiliza el catálogo expirado. Caps defensivos de laboratorio: 256 instalaciones, cuentas y descriptores agregados, no valores de producto. El reloj debe ser monotónico. No hay persistencia, token o conexión física; la revisión no es una credencial. La selección es exposición, no permiso. La política efectiva superior y el schema real deben ser aplicados por el broker existente antes de cualquier invocación. En producción, cualquier acción o entorno que requiera revisión específica debe recibir aprobación real vinculada a argumentos, target y política.

`ai-model-store::compatibility` compara límites y mediciones suministradas con el perfil exacto. La memoria host/device debe ser independiente; no suma RAM compartida ni afirma compatibilidad efectiva. Sin medición exacta devuelve Unknown salvo contexto explícitamente excedido. `PortablePreferences` reutiliza las dos preferencias F01, con formato canónico provisional, sin campos libres; la previsualización no aplica cambios. No es exportación de configuración completa.

No se eligen endpoints, OAuth, SDK, formato final de manifests, valores de producción ni políticas de distribución. Ver D133–D141.
