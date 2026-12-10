# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F11/F11a/F11b fetch/browser: 16 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. FSM y metadata, texto plain UTF-8 y citas exactas. No DNS, HTTP, TLS, browser, WebView2, OS isolation, IPC ni red. Ver `docs/evidence/f11-browser-fetch-lifecycle/closure.md`.

Endurecimiento: Intent expone URL exacta y revalida approval expiry durante efecto; revalidate permite detectar revocación del broker antes de continuar. Browser revalidate comprueba modo/target y autoridad viva, conserva identidades de host retiradas dentro de pool y cuarentena ante reuse. Tres pruebas adicionales escritas, no ejecutadas. El adapter debe invocar revalidate y garantizar parada física/atomicidad de revocación con transporte; no garantía OS ni persistencia.

F11c: 12 pruebas Rust nuevas escritas, no ejecutadas (28 acumuladas en PR #16). Sin nuevas dependencias/migraciones. No se ha ejecutado HTML/JS, navegador, IPC, red ni filesystem. Ver docs/evidence/f11c-artifact-preview/closure.md.
