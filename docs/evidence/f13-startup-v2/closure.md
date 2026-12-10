# F13 — bootstrap y peticiones tipadas v2


F13 bootstrap v2 tipado: `wire_v2::startup` proyecta InitializeResponse/GetAccountResponse/ModelListResponse desde el pin 3ce49ef; valida schema/release, revisión efectiva de codexHome, identidad ChatGPT (userId obligatorio), modalidad Subscription verificada por host y catálogo completo con ID/slug exactos, visibilidad, modalidades y esfuerzos. El catálogo no prueba entitlement; se exige evidencia independiente. `Process::bootstrap_pinned` conecta decoder y requests tipados initialize/account/read/model/list; explicitGatewayOauth=true, sin experimental/attestation/refresh/override ni opt-out de eventos. Builders puros adicionales para texto e interrupt; todavía no cableados a send. Siete tests escritos, no ejecutados. Sin deps/migraciones nuevas. Paginación, permisos/config efectiva, login, thread start/resume, cuotas completas y daemon pendientes. Claude SDK sigue bloqueado por A2. Ver docs/evidence/f13-startup-v2/closure.md.

Fuente exacta: https://github.com/openai/codex/tree/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/app-server-protocol/schema/typescript

Tipos revisados: InitializeParams, InitializeResponse, ClientInfo, InitializeCapabilities, GetAccountParams, GetAccountResponse, Account, PlanType, ModelListParams, ModelListResponse, Model, ReasoningEffortOption, ReasoningEffort, InputModality, TurnStartParams, UserInput y TurnInterruptParams. Proyección manual parcial, no validación completa ni SDK generado. No se almacenan ni registran email, workspaceName o userId; el host verifica la identidad mediante mapeo autorizado, no hash de email ni tipo de cuenta por sí solo. Los callbacks son un límite de confianza todavía pendiente de implementar en producto. El schema digest lo verifica el host, no el parser. No se cambia policy o servicio de suscripción. Se rechazan resultados paginados hasta soporte de cursores acotados; no se omiten notificaciones para fingir compatibilidad. Los builders start_text/interrupt no son grants ni envío; aún falta enlace verificado de native IDs y thread policy al envío físico. No se ha conectado proveedor ni iniciado login. La API bootstrap lab genérica permanece accesible y no debe exponerse a IPC sin control.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
