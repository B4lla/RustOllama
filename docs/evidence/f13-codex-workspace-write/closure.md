# F13 — workspace-write y evidencia de parches

F13 Codex workspace-write lab: Review separado, confirmación explícita, lease/conexión/política/root/containment revision exactos, expiración y permisos negociados; sólo hilo nuevo, default read-only. Solicita sandbox workspace-write + on-request/user, config sandbox_workspace_write sin red, sin tmp ni roots extra; verifica respuesta exacta y exige Host::verify_write_profile independiente. File approval sólo aceptable con proof write vigente y revalidación independiente de efecto, nunca grantRoot, network o session grants. FileChange item tipado con path/kind/move/diff acotados, hash, rechazo de traversal/duplicados y evidencia Host::file_change; no aplica parches. Cinco pruebas escritas no ejecutadas; CI anterior 48595263631 failure, Cargo.lock previamente ausente. No aislamiento físico implementado, no garantía de aprobación por cada efecto interno de sandbox, no resume write, no persistencia del efecto ni UI. Host/daemon debe asegurar contención real, pre/post hashes y reconciliación; callbacks default deny. Sin deps/SQL; PR #13/#18/#24 intactas.

Fuentes oficiales: pin 3ce49efb2151da65cd03d45b6ba46441b7edcfcd, app-server-protocol/schema/json/v2/{ThreadStartParams,ThreadStartResponse,ThreadResumeParams,ThreadResumeResponse,ItemCompletedNotification}.json y codex-rs/core/config.schema.json (SandboxWorkspaceWrite). La configuración enviada se restringe a campos documentados, la respuesta debe corresponder al perfil exacto; el legacy sandbox no prueba aislamiento ni activePermissionProfile. El host debe comprobar antes de launch y durante el turno contención de proceso/descendientes, canonical root, symlinks/reparse, perfiles, archivos protegidos, credenciales, red y presupuesto. El modo on-request permite que Codex actúe dentro del sandbox sin callback; no se promete Ask para cada escritura. No aceptar un callback de escape si la contención no está independientemente garantizada. No se toca el perfil read-only por defecto ni se reanuda un hilo write hasta persistir perfil. El file item no es la solicitud de aprobación: sus diffs son observación, host debe comparar efecto con autorización/precondiciones y stage evidence antes de correlación. El hash no autentica el efecto. No se guardan raw paths/diffs en tracker; no se modifica Git/archivos mediante la app.

## Validación pendiente

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::wire_v2::threads
cargo test --locked -p ai-provider-gateway codex::wire_v2::file_changes
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Cinco tests escritos, no ejecutados. Faltan fixtures end-to-end con proveedor y sandbox Windows/Linux, integración del host y persistencia exacta. CI anterior failure; no se modifica infraestructura compartida.
