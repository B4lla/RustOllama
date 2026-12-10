# ADR-104 — F16: una fuente de notificaciones y provisión de identidad Windows

Se comparte SourceLease por feature scheduler-lab-notice-host entre consumidor desktop y Linux anterior. Lock fijo notice-source.lock, marcador inmutable notice-source.v1 con rutas canónicas fuente/journal, publish no-clobber + sync. Un único journal admitido por raíz para consumidores actualizados; no rebind automático, rechazo de marker inválido o journal alternativo. Init reserva la fuente antes de instalar; fallo puede dejar una reserva que exige revisión. Journals anteriores: notice-adopt / adopt --confirm-exclusive-source preserva cursor, valida fuente/diario y requiere confirmación de operador de exclusión de consumidores anteriores. No se elimina ni importa otro journal, no se reenvía backlog. No protege clones, binarios antiguos o escritor local hostil; no reemplaza autoridad de producto. Las operaciones mantienen lease fuente y lease propia durante efectos. No se cambian tablas SQL.

Fuente MSI opt-in packaging/windows/scheduler-notice-lab.wxs, formato WiX v4, scope perUser, acceso directo Start Menu con System.AppUserModel.ID RustOllama.Scheduler.Lab. Instala únicamente binario explícito revisado y shortcut --help, marcador HKCU de componente; no elevación, autostart, custom action ni registro de activador COM. Procedimiento build/revisión/instalación manual en README, sin ejecutar ni distribuir MSI. Se selecciona WiX como mecanismo de laboratorio (no dependencia runtime, no decisión de instalador de producto). Referencia Microsoft y WiX en README. Prueba real de identidad/WinRT y packaging pendiente.

Dos tests unitarios de binding escritos no ejecutados. Validar:
- cargo test -p ai-agent-core --features scheduler-lab-operator --lib notice_source
- cargo test -p ai-daemon --features linux-scheduler-notice-lab --bin ai-daemon-notice-lab
- cargo test -p ai-agent-core --features scheduler-lab-operator --bin scheduler-probe
- procedimiento Windows packaging/windows/README.md

Se completa código local de notificaciones, incluyendo provisión por fuente MSI y exclusividad de consumidores actualizados, no gate de instalación/validación ni integración daemon/IPC de producto. Dependencias de producto F01/F06/F12/F15 y PRs #1/#3/#4/#11 abiertas al revisar; #2 fusionada. No merge ni modificación de otras PR. Cargo.lock ausente de rama, resolución/compilación pendientes.
