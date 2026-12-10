# F13 — logout nativo Codex con exclusión durable

F13 Codex logout nativo: `wire_v2::logout` proyecta la secuencia fijada account/read (sin refresh), account/logout sin params, ACK vacío y nueva lectura de cuenta sin identidad. `process::logout::execute` usa un hijo app-server exclusivo con entorno limpio, binario verificado, handshake y codexHome revisados, TTL total y revalidación; el diario añade LoggingOut con claim durable previo a spawn, generación exacta y cierre sólo tras readback, reap del hijo directo y evidencia independiente de cleanup/registro revocado. Cancelación, fallo o crash retienen el claim; reconciliación explícita no reanuda ni autoriza re-login. Cinco pruebas Rust escritas, no ejecutadas; sin dependencias ni migraciones nuevas. No revocación global remota, no registro/broker central concreto, integración obligatoria con daemon, expiración durante runs activos, aislamiento de árbol/ACL ni prueba real. PR #18/#24 no modificadas. Ver `docs/evidence/f13-codex-native-logout/closure.md`.

Fuentes oficiales en el pin `3ce49efb2151da65cd03d45b6ba46441b7edcfcd`: `codex-rs/app-server-protocol/schema/json/ClientRequest.json` (Account/logoutRequest: id y method requeridos, params null opcional), `v2/LogoutAccountResponse.json`, `v2/GetAccountParams.json`, `v2/GetAccountResponse.json`, `v2/AccountUpdatedNotification.json` bajo schema/json; README app-server: account/updated es snapshot, no autorización. Se conserva modo ChatGPT gestionado por Codex; sin tokens externos ni refresh solicitado.

El host debe revocar primero en el registro central y cercar la generación del diario. Si existe hold anterior, reconciliar tras salida/efectos; sólo Revoked sin hold permite claim LoggingOut. El journal conserva claim incluso después de reiniciar; el supervisor no puede recuperar ni reenviar un logout incierto. Una revisión independiente de salida/efectos y registry puede reconciliar a Revoked (nueva revisión/generación requerida) o LoggedOut si logout físico está acreditado. El host debe comprobar propiedad canónica, ACL/aliases, binario/release/config, ausencia de otros procesos, identidad/workspace exactos y evidencia independiente de credenciales locales no utilizables; no se lee auth.json ni se afirma revocación remota. El supervisor exige verificación positiva y rechazo de RPC/avisos inesperados; los avisos no sustituyen readback. Cualquier cancelación conserva el claim incluso si kill_on_drop no termina descendientes. No hay integración automática con otros adapters.

## Validación pendiente

```sh
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::wire_v2::logout
cargo test --locked -p ai-provider-gateway codex::profile_journal
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```

Pruebas escritas: secuencia y ACK, identidad errónea, respuesta ajena/readback con cuenta, aviso no autoritativo, claim durable/generación/expiry. No ejecutadas; falta prueba de proceso con binario oficial, expiración/cancelación y recuperación física.
