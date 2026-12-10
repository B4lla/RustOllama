# F14: Claude Code interactivo — handoff y lifecycle

## Alcance escrito (2026-12-10)

D107–D114/A2: la documentación oficial https://code.claude.com/docs/en/legal-and-compliance distingue el binario oficial sin modificar (login del usuario) de intermediación OAuth de terceros y Agent SDK. https://code.claude.com/docs/en/settings explica precedencia y recarga de configuración. No se presupone autorización para headless, integración estructurada ni gasto cero. No se fija release sin comprobarlo. No se llama al proveedor ni se ejecuta el CLI. El SDK lab preexistente queda sin cambios y no es una ruta de producto A2.

`claude::manual::Gate` es un consumidor de evidencia host-side para el modo humano. Preview exacto de cuenta/scope/epoch, binario oficial y release/hash, cwd/config y evidencia de modalidad permitida, facturación sin extra usage y revisión del workspace. Confirmación consumible, no argv, shell, prompt, tokens o captura de transcript. Handoff requiere un host externo autorizado que compruebe rutas reales, archivos, configuración efectiva, identidad y modalidad de login sin leer secretos. No impide cambios efectuados dentro del propio CLI; no es un control de facturación por sí mismo. Exclusión global del laboratorio, una sesión a la vez; revocación/drift/expiry solicitan stop. PID + identidad OS de inicio correlacionados con prueba de spawn y liberación de árbol; pérdida y regresión de reloj requieren reconciliación; no replay ni estado Completed de tarea. Proyección UI explícitamente humana, sin claims de eventos estructurados, cuota, resume o compactación automática. No cambia Codex ni el lifecycle compartido.

## Reproducción tras resolver toolchain/lockfile

```sh
cargo test --locked -p ai-provider-gateway --test claude_manual
cargo test --locked -p ai-provider-gateway --test claude
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

12 pruebas escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Caps defensivos (ruta/release) provisionales. No existe aquí spawn PTY, proceso, verificación criptográfica, autentificación de pruebas, integración daemon/UI, almacenamiento durable ni aceptación real. Faltan supervisor OS y autorización de modalidad, verificación del entorno efectivo (incluidas configuraciones gestionadas), política de extra usage y revocación efectiva, terminal F05, identidad y cuentas aisladas, medición, recuperación durable y evaluación de permisos. No habilitar producto hasta gates F01/F05/F06/F07/F12. F14a sigue bloqueada para control programático salvo interfaz oficial autorizada; el usuario puede operar el CLI nativo por sí mismo, no enviar slash commands desde el host. A2 mantiene presupuesto adicional cero; si no se puede descartar gasto adicional, bloquear lanzamiento y ofrecer modelo local.

Endurecimiento: sólo se admite el preview emitido y retenido por el Gate; un preview sustituido, retirado, inventado o invalidado por regresión del reloj no puede confirmarse. Dos pruebas negativas adicionales escritas, no ejecutadas.
