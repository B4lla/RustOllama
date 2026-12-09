# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

F12a/F19e credential broker: 16 pruebas Rust escritas, no ejecutadas. Sin dependencias ni migraciones nuevas. Broker central puro, grants de correlación no credenciales, efectos y redacción atestiguados por host. No acceso vault/GCM, Git, proveedores, red, mTLS ni permisos efectivos. Ver `docs/evidence/f12a-f19e-credential-broker/closure.md`.

Endurecimiento: revocación latched por AccountKey independiente del locator/generation; mapping de locator a cuenta/servicio y generación monotónica durante epoch, incluso tras completar; observación live monotónica y evidencia nueva para extender lease; finish revalida autoridad antes de aceptar resultado. Gate A2 global conservador: una operación nativa activa o incierta impide otras cuentas nativas hasta reconciliar, sin bloqueo de Git independiente. Cuatro pruebas adicionales escritas, no ejecutadas. El host debe autenticar identidad nativa (aliases internos no son identidad real), persistir latches y asegurar cero coste en el adapter oficial. No mide ni garantiza facturación real.
