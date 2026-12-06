# Ruta de cierre F00/F01 — bloques completos, no microincrementos

Fuente de aceptación: PLAN.md §4, F00/F01, §13 y A1–A5 aprobadas. Esta matriz no reemplaza el plan ni autoriza excepciones.

| Bloque | Estado de implementación | Evidencia necesaria para cierre | Dependencia |
|---|---|---|---|
| F00 reproducibilidad | Workspace, pins, CI y scripts escritos; no Cargo.lock | Toolchain 1.85.1, revisar resolución/licencias/MSRV, guardar Cargo.lock, fmt/clippy/tests/build locked y CI Linux/Windows | Acceso al toolchain y dependencias |
| F00 UI nativa | Fixtures y guía; no prototipo comparable medido | GPUI/Floem (o alternativas), 10k mensajes, editor grande, ANSI, P95, accesibilidad/DPI/IME, ADR-001 | Windows, SDK/GPUs |
| F00 auditoría/spikes | Índices y probes, no decisiones de compatibilidad real | Revisar upstream/licencias, ejecutar CPU/CUDA, Arc/RPC si accesibles, PTY/vault/WebView2 y login oficial | Binarios/modelos aprobados, hardware/cuentas |
| F01 persistencia y recuperación | Esquema 10, journal, historial, catálogo, preferencias, sesiones, jobs, cuarentena de restore escrita | Ejecutar Rust y pruebas de migración, proceso SIGKILL, disco, transacciones y límites; no afirmar persistencia de UI | F00 build |
| F01 IPC e identidad | UDS Linux diagnóstico, binding y replay de metadata | Named Pipe Windows SID/ACL, identidad por app, protocolo de producto, integración UI, prueba de otro usuario | F00 contratos y build |
| F01 backup/restore A4 | Manifiesto y auditoría de terminales, restore restringido de fixtures | Vault, cifrado autenticado, inventario DB/CAS, ledger y reconciliación de supresiones, retención 7/4 y restauración en destino nuevo, evidencia de fallo; verificar exclusión de secretos | D241–D246, identidad y formato |
| F01 ciclo de vida A5 | Preferencia y daemon diagnóstico; sin supervisor real | Arranque progresivo, tray, cierre/reapertura UI, supervivencia de jobs, leases, idle, cierre y recuperación de procesos huérfanos | Decisión UI, IPC y supervisor |
| F01a/b/c producto | Contratos parciales | Lazy startup medido, múltiples chats/proyectos reales, aislamiento, journal/timeline/búsqueda y rendimiento según plan | F01/F02 base según gates |

## Orden recomendado de ejecución

1. Completar todo el bloque F00 reproducibilidad antes de más contratos: `rustup show`, `cargo generate-lockfile` (requiere acceso autorizado), revisar `Cargo.lock` y `cargo metadata --locked --format-version 1`. Guardar lockfile revisado y ejecutar `scripts/validate.sh` y `scripts/validate.ps1`. Corregir fallos reales, no reinterpretar los tests omitidos.
2. Cerrar F00 UI y auditoría/spikes conjuntamente. Usar `docs/performance/UI_SPIKE.md` y fixtures, registrar resultados y ADR. Las excepciones opcionales requieren justificación explícita del plan.
3. Consolidar F01 persistencia/IPC/supervisor como bloque funcional con pruebas de proceso en ambas plataformas. Pruebas focalizadas: `cargo test --locked -p ai-persistence -p ai-ipc -p ai-daemon`. `cargo test --locked -p ai-persistence --test restore_audit` y `cargo test --locked -p ai-daemon --test smoke` cubren el nuevo código si compila.
4. Cerrar conjuntamente backup A4 e identidad/restore, sin activar datos sensibles hasta probar los gates. Después integrar shell, tray y lifecycle A5; ejecutar escenarios de aceptación de PLAN.md §4 (reapertura UI, SIGKILL y recuperación, usuario distinto, restore). Revisar F01a/b/c y F02 según dependencias.

No se ha cerrado F00, F01 ni ninguna fase principal. Este documento agrupa el trabajo restante por bloques, no lo elimina. F00 necesita entorno real; seguir añadiendo contratos sin compilación acumula deuda.
