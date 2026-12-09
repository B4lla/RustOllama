# ADR-055 — RemoteRunner F19b

Estado: laboratorio integrado sobre PR #14; sin ejecución. Numeración a reconciliar con ramas paralelas.

- Reutilizar control::Coordinator, supervisor::Supervisor, Mirror y Harness reales; single job por runner. No segundo ledger F21. Nodo lógico vinculado por digest de peer/epoch control; host autentica y traduce scope, verifica reserva externa, exact snapshot pin, local model/runtime/config/device. No fallback ni provider, read/search sólo, offline sin secretos.
- Start/Ready, turns, usage, tools y approval mediante Harness y broker, receipts exactos y acotados, sin ejecución física. Live receipt monotónico y TTL, control online, mirror lease y deadline comprobados; pérdida/cancel/revoke conservan hold. Cleanup exacto confirma árbol ausente/reserva liberada/pin release/effects resolved. Resultado local referencial y texto, sólo protocolo completado, no claims verificadas ni certificación de head; no resultado tardío ni replay.
- 11 pruebas Rust nuevas escritas, no ejecutadas. Cuatro dependencias internas ya presentes en workspace, sin crates externos o migraciones; lockfile pendiente. F15/F21/F05/F04/F02/F01/F19a pendientes de integración y validación. Escritura aislada y patch, tests F19d, mTLS/registry, runtime y aceptación hardware no cerrados.
