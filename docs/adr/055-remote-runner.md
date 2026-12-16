# ADR-055 — RemoteRunner F19b

Estado: laboratorio integrado sobre PR #14; sin ejecución. Numeración a reconciliar con ramas paralelas.

- Reutilizar control::Coordinator, supervisor::Supervisor, Mirror y Harness reales; single job por runner. No segundo ledger F21. Nodo lógico vinculado por digest de peer/epoch control; host autentica y traduce scope, verifica reserva externa, exact snapshot pin, local model/runtime/config/device. No fallback ni provider, read/search sólo, offline sin secretos.
- Start/Ready, turns, usage, tools y approval mediante Harness y broker, receipts exactos y acotados, sin ejecución física. Live receipt monotónico y TTL, control online, mirror lease y deadline comprobados; pérdida/cancel/revoke conservan hold. Cleanup exacto confirma árbol ausente/reserva liberada/pin release/effects resolved. Resultado local referencial y texto, sólo protocolo completado, no claims verificadas ni certificación de head; no resultado tardío ni replay.
- 14 pruebas Rust nuevas escritas, no ejecutadas. Cuatro dependencias internas ya presentes en workspace, sin crates externos o migraciones; lockfile pendiente. F15/F21/F05/F04/F02/F01/F19a pendientes de integración y validación. Escritura aislada y patch, tests F19d, mTLS/registry, runtime y aceptación hardware no cerrados.

Endurecimiento F19b: prepare_completion verifica resultado del Harness y autoridad/reserva activa antes de parada, conserva digest/proceso/evidencia/usage; finish exige cleanup de ese proceso y pin/reserva/efectos sin requerir reserva aún activa. Pérdida, vencimiento o cancelación invalidan completion incluso durante teardown; resultado tardío no acredita éxito. Artefactos de herramientas retienen hash de request/result, bytes y evidence, cap 8 MiB total. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de verificar permiso vivo entre efectos, identidad, materialización, redacción y release físico.

### Reconciliación R6.5c.1: intent y recibo físico en el host

El host Linux opt-in conserva el checkpoint v2 privado en el mismo slot
de F01, con un identificador de reserva inmutable y una única intención
de despacho. El proceso observado queda ligado al intento antes de
ready; si faltan observaciones no se reejecuta. El host sólo persiste un
Finished creado al cerrar el Runner con una revisión exacta de árbol,
reserva y efectos. NeverLaunched exige una prueba positiva independiente.
Una copia de checkpoint v1 no implica ausencia de proceso. El testigo
cgroup de F18 se reutiliza para observar el grupo original vacío después
de cercar el gate, pero no certifica por sí solo dicho fence, la
liberación física de capacidad ni la identidad del peer. El controlador
físico y la ruta remota autenticada siguen pendientes. No se usan
participantes/reservas F20 como sustitución de F19b. Ver
[reconciliación global](../integration/reconciliacion-global.md).
