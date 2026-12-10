# F13 — hilos y envío tipado v2


F13 hilos v2: Plan privado liga review de release/identidad/lease/conexión/binding/policy/caducidad con modelo, cwd y mapeo nativo exactos; serializa thread/start y thread/resume (sólo ID, excludeTurns) para perfil read-only/never/user sin red ni tier extra. Respuestas tipadas exigen estado idle, modelo/cwd/proveedor/política/sandbox/effort exactos, sin historial embebido y con evidencia host independiente. Transport conserva proof por lease, bloquea reply genérico durante plan, Process ofrece open_thread_pinned/send_text_pinned/interrupt_pinned/poll_pinned, con revalidación y round-trip de turn ID. Book sigue exigiendo mapeo/checkpoint. Cuatro tests escritos, no ejecutados. Sin deps/migraciones nuevas. No es sandbox OS ni autorización de login; faltan thread/started temprano, eventos item, recuperación historial/paginación, prueba en nuevo lease de worker reutilizado, perfil escritura con broker efectivo, daemon/UI y Claude. Ver docs/evidence/f13-thread-v2/closure.md.

Fuente exacta: https://github.com/openai/codex/tree/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/app-server-protocol/schema/typescript/v2

Tipos revisados: ThreadStartParams, ThreadStartResponse, ThreadResumeParams, ThreadResumeResponse, Thread, ThreadStatus, SandboxMode, SandboxPolicy, AskForApproval, ApprovalsReviewer, TurnStartParams y TurnInterruptParams. Subconjunto conservador deliberado, no decisión de UX permanente: read-only, approvalPolicy never, reviewer user, networkAccess false, sin service tier extra. No se afirma que la política impida todos los efectos nativos; el host debe revisar aislamiento, instrucciones, herramientas, perfil y configuración efectiva independientemente. La propiedad y la historia de resume deben verificarse fuera del parser; no hidrata cursores. No se envía texto sin bind_native y prueba de hilo vigente; se conserva API genérica de laboratorio, no exponer a IPC. No se admite rejoin activo ni steering. La notificación thread/started y otros eventos anticipados aún pueden poner en cuarentena la conexión; interoperabilidad real pendiente. No se inicia proveedor, login, API ni cambio de cuenta. A2 intacta.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
