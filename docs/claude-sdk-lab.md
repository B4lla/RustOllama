# F14 — contrato aislado de Claude Agent SDK

## Fuentes y alcance

PLAN.md F14/F14a es la autoridad. Documentación oficial consultada el 2026-12-05:

- https://code.claude.com/docs/en/agent-sdk/typescript — superficie TypeScript, query, sesiones, eventos, métodos y hooks; no es una versión fijada del paquete.
- https://code.claude.com/docs/en/agent-sdk/permissions — precedencia de hooks, reglas y callback; no todos los tools pasan por `canUseTool`.
- https://code.claude.com/docs/en/legal-and-compliance — condiciones de distribución de Claude Code sin modificar y autenticación propia del usuario; no equivale a autorización de mediación OAuth por un tercero.

No se descarga el SDK ni se elige versión o modalidad comercial. El contrato Rust sólo contempla la rama nativa API como subconjunto conservador; no declara ilegales ni incompatibles otras modalidades. CLI oficial, login en binario sin modificar, SDK y headless deben distinguirse y validarse separadamente. No se captura OAuth ni se emula identidad. No se deduce cuota de tokens. No se modifica el plan ante posibles cambios de términos: D107 recoge la decisión pendiente.

## Componente

`ai-provider-gateway::claude::Query` reutiliza Binding/ThreadBinding F12 y UsageReport. Una query por instancia y referencias internas host-side (worker fresco, run, session, thread, policy); no es un schema SDK ni un protocolo sidecar definitivo. El host debe autenticar identidad real del worker y asignar referencias globalmente únicas. `ResumeRef` exige el thread/binding exacto y capability soportada, no prueba que exista una sesión nativa. Init correlacionado antes de aceptar eventos; secuencia contigua acotada a 65.536 (cap provisional). Rechazos no consumen secuencia: el futuro supervisor debe pausar/reconciliar, no saltar eventos inválidos. Los eventos desconocidos son sólo metadata y no autorizan efectos ni completan el run. No se retienen texto ni argumentos, únicamente referencias de evidencia; esto no acredita redacción del transporte.

Una solicitud de permiso pendiente por query, fijada a worker/run/session, secuencia, revisión de política, SHA-256 de los argumentos, preview y caducidad. Sólo una decisión explícita sobre esa solicitud exacta; allow requiere revalidación F12 y misma revisión de política. Deny sigue disponible al expirar/revocar la misma cuenta. No es autorización: el host debe aplicar broker F05, autenticar al revisor, comprobar digest y preview y hacer atómica la decisión y el callback; además, las reglas/hook del SDK deben impedir bypass de callback. Cancelar invalida aprobación pendiente, exige que el host deniegue/aborte callback y distingue solicitud de resultado efectivo. EOF sin terminal produce Unknown; no se interpreta como éxito o cancelación. Resultado tipado definitivo sólo tras init y sin callback pendiente. No se modela cancelación durante arranque ni error previo a init; supervisor futuro debe reconciliar esas situaciones. Terminal no prueba liberación del proceso. No se duplica loop de agente del proveedor.

Uso: última observación F12 atribuida a query, billing API y capability explícita; no suma tokens, no calcula coste, ni saldo/ventana de suscripción. Los valores desconocidos permanecen desconocidos. No se integran costes, discovery, MCP, hooks reales, subagentes, compacción, ni decoder de SDK. No se resuelve paralelismo de callbacks ni eventos anteriores a init, errores nativos, timeout, cierre efectivo de árbol o persistencia/recovery. Todo ello está en D107–D114.

## Reproducción

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway --test claude
cargo test --locked -p ai-provider-gateway --test gateway
cargo test --locked -p ai-provider-gateway --test codex
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Revisar lockfile/MSRV antes de usar `--locked`. 14 tests Rust escritos: admisión, identidad/orden, reanudación, permisos exactos, caducidad/revocación, cancelación, resultado desconocido, usage y límites. No ejecutados en esta entrega. No hay evidencia de interoperabilidad, autenticación, permisos efectivos o seguridad. Los gates de F12/F05/F01/F06/F07 siguen abiertos.

## Modo humano CLI (separado de SDK)

Ver `docs/evidence/f14-claude-manual/closure.md`. No se abre una ruta de SDK de suscripción; API facturable bloqueada por A2. El handoff explícito no ejecuta el binario, no captura login ni autoriza acciones por sí mismo.



F14: supervisor host-side de terminal humana con aislamiento requerido, stop y release exactos. Backend físico y UI pendientes. Ver docs/evidence/f14-claude-supervisor/closure.md.


F14 preflight físico y reserva local: I/O escrito, sin spawn ni credenciales. Aislamiento OS real y conexión a supervisor pendientes. Ver docs/evidence/f14-claude-native-preflight/closure.md.


F14 supervisor durable y PreparedHost compuestos; backend Platform y fuente durable de Review pendientes. Ver docs/evidence/f14-claude-durable-supervisor/closure.md.


F14 Journal v2 y recover_saved escritos; metadata privada codificada, no cifrada; identidad durable del árbol y backend OS pendientes. Ver docs/evidence/f14-claude-review-recovery/closure.md.


F14 recibos persistentes y correlación de recovery: identidad histórica, no prueba de OS ni árbol. Ver docs/evidence/f14-claude-process-receipts/closure.md.


F14 observación física Linux escrita, Windows Unsupported. No prueba containment ni release. Ver docs/evidence/f14-claude-os-identity/closure.md.


F14 Windows read-only observation optional and OS-checking host decorator written; no actual native terminal or process containment. Ver docs/evidence/f14-claude-windows-observation/closure.md.


F14 Windows Job Object lab written behind feature; only fixture can create/resume, no real provider launch or atomic custody claim. Ver docs/evidence/f14-claude-windows-job/closure.md.


F14 Windows JOB_LIST fixture and durable resume receipts written; product launch, independent tree/terminal release, isolation and native validation pending. Ver docs/evidence/f14-claude-windows-atomic/closure.md.


F14 two-stage durable supervisor and host adapters written; no production native backend, input or real Claude launch. Ver docs/evidence/f14-claude-staged-supervisor/closure.md.


F14 Windows fixture Platform now composed with durable staged supervisor; no real Claude or terminal release proof. Ver docs/evidence/f14-claude-native-supervisor-bridge/closure.md.


F14 metadata-only strict human terminal access written, default deny and no generic PTY fallback. No physical terminal backend. Ver docs/evidence/f14-claude-human-terminal-boundary/closure.md.


F14 ephemeral terminal data plane written; no native transport, renderer or production terminal enforcement. Ver docs/evidence/f14-claude-live-surface/closure.md.


F14 configuration review inventory and optional preflight written; no real discovery, config mutation or provider invocation. See docs/evidence/f14-claude-config-review/closure.md. Nine tests written, not run.


F14 A2 capability catalogue written: native human support vs unknown/unsupported/blocked, no automation or measured telemetry. Six tests written, not run. See docs/evidence/f14-claude-capability-policy/closure.md.


F14 account authorization pin and strict route dispatcher written; no actual authority, physical terminal, provider calls or product router. Eight account tests written, not run. See docs/evidence/f14-claude-authorization-dispatch/closure.md.

F14: replay acotado del dispatcher, revocación durante creación suspendida y catálogo invalidado de forma irreversible por worker; diez pruebas adicionales escritas, no ejecutadas.


F14 daemon-worker session control written; seven additional tests not run. No IPC/daemon registration or real terminal. See docs/evidence/f14-claude-daemon-session-control/closure.md.


F14 versioned Claude-specific IPC payload adapter written; seven mock tests not executed. No authenticated listener or daemon registration. See docs/evidence/f14-claude-ipc-wire/closure.md.
