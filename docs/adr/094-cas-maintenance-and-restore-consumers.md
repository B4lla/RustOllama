# ADR-094 — F03: consumidores operativos de GC y restauración

Estado: código funcional del laboratorio local, no producto. Reutiliza ADR-067–070, 079–085 y 093. El CLI shared-cas-probe expone retiro lógico, marcado con gracia 24h, preparación por digest de plan, listado y revisión de operaciones, cuarentena, restauración de cuarentena, cancelación y purga explícita. Cada cambio requiere revisión de estado exacta; purga exige confirmación distinta. Se conserva metadata/tombstones, no secure erase ni borrado automático. El reloj CLI es suministrado por operador y no constituye una fuente autenticada.

El daemon CAS opt-in Windows/Linux incorpora preview/apply de restauración cifrada full y diferencial mediante el broker OS existente. Exige autoridad actual, scratch privado explícitamente autorizado, claves correctas, raíces disjuntas, destino vacío, digest revisado y preservación de tombstones. El apply vuelve a verificar; publicación de index al final; no cutover. No exportar claves ni usar credenciales en argumentos. Los IDs de clave no son material secreto. Cancelación cooperativa y worker dedicado. ACL Windows, exclusión física, autoridades distribuidas y validación de crash siguen pendientes.

El servicio de backups automáticos ya implementado ADR-082–084 permite configurar on/off y minuto UTC, persistir política y ejecutar servicio foreground explícito. Se marca objetivo local de configuración, no autoarranque OS ni integración producto. Cuatro pruebas nuevas escritas, no ejecutadas; dos CLI GC y dos parse restauración. Sin dependencias ni migración nueva.

Validación:
- cargo test --locked -p ai-model-store --features shared-cas-cli --bin shared-cas-probe
- cargo test --locked -p ai-model-store --features encrypted-backup-lab --test store
- cargo test --locked -p ai-daemon --features linux-cas-backup-lab --bin ai-daemon
- cargo test --locked -p ai-daemon --features windows-cas-backup-lab --bin ai-daemon (Windows)

No se ha realizado ninguna purga, restore real, ejecución de backup ni modificación de datos de usuario.
