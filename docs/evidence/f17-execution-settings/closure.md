# F17 — ajustes de ejecución y perfiles heredables

D19/D49/D72/D89/D116/D129/D140. Se amplía la allowlist JSON v2 (los campos nuevos ausentes no se serializan) y el fragmento SQL avanzado todavía sin numerar. 20 campos: ventana, output, margen, threads, capas GPU, deadlines, sampling fijo entero (milli), seed, pasos/calls/tokens/deadline/repeats del agente, paralelismo hijos/jobs, preferencia continuar jobs al cerrar y visibilidad de usage. Caps defensivos alineados al runtime/harness existentes, no presets de producto ni medición física; candidatos sampling 0–2 temperatura, top-p 0.001–1, top-k 0–1024, seed positivo hasta i32 max, jobs 1–16. No añadir campos de política de red/permisos, rutas, cuenta, secretos, coste API o fallback: A2 0 EUR permanece inalterado. No aplicar por import configuración de seguridad.

Preview muestra perfil efectivo proyectado, valida output+margin<window incluso por herencia, fingerprint incluye estado anterior, aplica y revalida dentro de la misma transacción; EffectiveSettings expone valores y procedencia por campo. Otros scopes pueden modificar herencia posteriormente: revalidación antes de cada run. Impact clasifica UI live, próximo run, reload runtime y próximo dispatch; no cambia un proceso activo ni afirma hot reload efectivo. Sin schema avanzado integrado, cambios avanzados permanecen bloqueados; no activar fragmento fuera de migración coordinada.

execution::prepare_local reutiliza ai_runtime::Profile::validate, backend ya admitido por host, sin fallback ni estimación hardware. Baseline y ceilings explícitos, no defaults nuevos; rechazo si excede límites de recursos/modelo/budgets, cálculo de input budget con margen, parámetros de harness/scheduler preparados sin ejecutar. Sampling explícito no soportado por Profile actual: error y lista de campos para UI en vez de ignorar; 400k trigger no aplicable al runtime local con ventana <=131072. Compactación, budget de agente, scheduler y preferencias UI requieren consumo real de host. No crea conexión, proceso ni permiso ni garantiza medición. Cambios sólo persistence; no modificar runtime/Arc/NPU/distribución. Dependency interna ai-runtime; ninguna crate externa nueva.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-persistence --test execution_settings
cargo test --locked -p ai-persistence --lib execution_settings_tests
cargo test --locked -p ai-persistence --test portable_settings
cargo clippy --locked -p ai-persistence --all-targets -- -D warnings
```
Cinco pruebas nuevas escritas, no ejecutadas; pendiente migración coordinada con PR #1, adapter real sampling/harness/scheduler y UI, reset scoped, profiles nombrados, hot reload seguro. Marketplace Registry/firmas/OAuth sigue pendiente.

## Edición individual y preview de ejecución en daemon

Profile::single_field usa allowlist y validación canónica, reutiliza preview/apply de preferencias heredadas y muestra impacto por campo. lab-preview-setting/lab-apply-setting permiten editar los 29 campos por ámbito sin archivo portable. Instance::prepare_scoped_execution resuelve owner/scope y exige schema avanzado, valida contra baseline/ceilings explícitos con prepare_local. lab-preview-execution-settings proyecta runtime, budget agente, concurrencia, contexto útil y compaction, rechaza sampling no soportado y límites excedidos; no inicia proceso ni reserva hardware. No modelo predeterminado, permiso o fallback implícito. Pendiente consumo en runtime/scheduler y UI; sin compilación/validación manual.

Scheduler::set_parallel_limit recibe preferencia resuelta y techo autorizado, cambia admisión de próximos claims y conserva slots ocupados (incluido Unknown) aunque se reduzca el límite. parallel_limit muestra límite/ocupación por scope. No crea autorización ni libera leases. Consumo desde scheduler productivo y persistencia de configuración pendientes.

## Configuración restrictiva de permisos, terminal, Git y navegador

Policy::restrict intersecta reglas vigentes con restricciones de ámbito exacto: Deny se conserva incluso si Settings solicita Ask, no se crea grant ausente. Daemon operational_policy (feature credential-marketplace existente) adapta siete efectos; los habilitados exigen Ask, los deshabilitados Deny. GitMutation no autoriza push ni sustituye F08. RemotePolicy::narrow sólo reduce allowlist/budgets o desactiva; no habilita una política deshabilitada. execute_reviewed verifica scope, techo timeout/output y aprobación actual antes del spawn del binario confiable; no sandbox ni control de descendientes. No persistencia ni API IPC nuevas, falta integrar autoridad #13 y consumidores productivos; sin compilación/validación manual.

## Persistencia no portable de restricciones

owner_operational_settings staged: máscara de siete efectos (bit=Ask si autoridad base permite, unset=Deny), límites terminal y browser, revisión monotónica por UID/owner. Daemon lab-show/preview/apply-safety-settings con fingerprint exacto y transacción; no se activa schema ni crea grant. operational_policy::resolve comprueba owner de scope y lee límites actuales, intersecta Policy y presupuestos de RemotePolicy, unset restrictivo, schema ausente error. El host debe mantener fence y re-resolver antes de dispatch; sin autoridad #13 integrada, IPC/UI o ejecución real.
