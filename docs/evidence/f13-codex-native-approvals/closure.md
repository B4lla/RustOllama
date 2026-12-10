# F13 — solicitudes nativas y diffs Codex

F13 tools Codex: pinned decode de item/commandExecution/requestApproval y item/fileChange/requestApproval, digest de wire y efecto canónico independiente, preview redactado y grant Ask consumible; nueva ruta de respuesta pinned revalida auth, efecto y política antes de staging y escritura. TTL también limita espera de serverRequest/resolved. Diff turn/diff/updated acotado y correlacionado, evidencia solamente, no aplica parches. Rechaza stdin/humanCommand, callback múltiple, environment, grantRoot, network y policy amendments; perfil actual read-only/never no se modifica, file approval sólo cancel, no habilita edición real ni garantiza que todos los comandos nativos pasen por aprobación. Host callbacks default deny. Cinco tests escritos no ejecutados. Sin deps/SQL; PR #13 y #18 intactas. Pendiente perfil workspace-write explícito, sandbox OS/efectos, item patch exacto, diff UI, host y broker real, fixtures y aceptación.

Fuentes oficiales: pin 3ce49efb2151da65cd03d45b6ba46441b7edcfcd, app-server-protocol/schema/json/ServerRequest.json (CommandExecutionRequestApprovalParams, FileChangeRequestApprovalParams, CommandExecutionApprovalDecision), v2/TurnDiffUpdatedNotification.json. CommandActions/reason no prueban autorización; host debe revisar comando, cwd, precondiciones y sandbox efectivo, y file item/patch independiente. Wire hash no identifica efecto físico. Approval Gate vincula RPC ID, lease, thread, account, scope, policy, preview y TTL al digest; ruta genérica lab no puede aceptar Checked. Host revalida otra vez inmediatamente antes de escribir; no atomicidad con revocación ni prueba de ejecución aislada. Cancel no garantiza terminación. Diff acumulado por turno se entrega como evidence redacted tras correlación, nunca se ejecuta. PR #13 tool invocation se mantiene independiente (catálogo MCP); no se inventa otro broker. El Host debe stage evidencia antes de correlación y confirmar sólo con sink. No se modifica thread/start ni resume: read-only/never; pendiente revisión de modo workspace-write y política on-request, comprobar requisitos efectivos y contención. No declarar tool execution operativo.

## Validación pendiente

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::wire_v2::approvals
cargo test --locked -p ai-provider-gateway lifecycle::dispatch::transport::approval
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Cinco tests escritos; no ejecutados. CI anterior 48594148445 failure; Cargo.lock era bloqueo acreditado en CI previo. No se modifica infraestructura compartida. Faltan pruebas host/diff/approval end-to-end y modo write.
