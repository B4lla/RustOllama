# F13 — supervisor exclusivo de alta Codex


F13 supervisor de alta Codex: process::onboarding::LoginProcess separa el child de OAuth del Pool de inferencia. Prepared liga binario SHA256, paths canónicos disjuntos, review/connection/profile y fingerprint; Host reclama perfil exclusivo durable antes de spawn (contrato, no registry implementado). app-server directo con env_clear, stdio y stderr descartado; initialize/initialized correlacionados, codexHome comprobado, IDs a partir de 2. Integra auth::Attempt con send tipado, navegador explícito vía host, poll acotado y latch ante cancelación, TTL/revocación antes y después de I/O. Registration sólo tras receipt, salida directa y evidencia independiente de cleanup; no libera claim ni registra credencial, abort deja reconciliación. Cuatro tests escritos, no ejecutados; sin deps/migraciones nuevas. No browser real, registry durable, ACL/OS tree isolation, logout ni vault; host debe implementar claim/verify_exit y persistir antes de nueva inferencia. No Claude/PR #18 modificadas. Ver docs/evidence/f13-codex-oauth-process/closure.md.

El supervisor no utiliza una cuenta ya activa ni arranca un worker de inferencia. Host debe comprobar ausencia de credenciales preexistentes, configuración oficial, ACL, alias/reparse points, aislamiento de red y ownership del perfil; account/read verifica el estado inicial. claim_launch debe persistir y excluir todos los caminos de inferencia y onboarding en el principal, incluso después de crash. No equivale a un lock OS. No hay PATH heredado, tokens, shell ni browser embebido. La URL sólo llega al callback oficial revisado. El host debe verificar configuración y routing reales antes de aceptar receipt. El cierre usa kill/reap del hijo directo (no apagado graceful); verify_exit independiente debe demostrar persistencia de login y ausencia de recursos/descendientes pendientes. No se publica Registration si I/O/cleanup falla. Abort no libera claim. El host debe tratar drop/cancel como incierto hasta reconciliar el journal, y registrar generación+transferir claim en transacción propia. No se afirma interoperabilidad, no se ejecutó ningún proveedor. Se conserva A2, no login automático ni rotación. PR #18 y Claude PR #24 independientes.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```
