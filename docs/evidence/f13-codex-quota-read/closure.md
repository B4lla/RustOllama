# F13 — lectura nativa de cuotas Codex

F13 cuotas Codex: lectura tipada account/rateLimits/read para hilo nativo verificado, con excludeResetCreditDetails=true y supportsLunaReserve=false; exige revisión de autenticación y evidencia/identidad de cuenta independiente. Proyección single/multi-bucket sin doble conteo, porcentajes reportados (incluido >100), duración/reset Unix, ordinaryUsageAllowed nullable, saldo decimal exacto, créditos disponibles/reset count, spend control/unit y cap unlimited sin interpretar 100 como saldo. Transport conserva snapshot por lease, invalida al refrescar, recibir sparse/error o perder conexión, no merge ni inferencia de gasto. Seis tests escritos, no ejecutados; sin deps ni SQL. No redeem/reset, fallback ni rotation; datos no son permiso de gasto. Pendiente host/registry PR #18, cuenta/clock Unix coherente, persistencia/UI, consumo acumulado real y prueba de proveedor. Ver docs/evidence/f13-codex-quota-read/closure.md.

Fuentes oficiales: pin 3ce49efb2151da65cd03d45b6ba46441b7edcfcd, app-server-protocol/schema/json/ClientRequest.json (GetAccountRateLimitsParams), v2/GetAccountRateLimitsResponse.json y v2/AccountRateLimitsUpdatedNotification.json. Se utiliza threadId del proof; se omiten detalles de reset credits y se desactiva supportsLunaReserve. Multi-bucket presente sustituye histórico incluso si vacío; no mezclar. Máximo local 16 meters/32 windows, ids ASCII acotados, sin display text ni accountId retenido, decimales sin conversión. Reset/TTL no implican recuperación. El acceso a snapshot enriquecido se invalida al alcanzar cualquier reset observado. Clock debe usar Unix epoch ms.

## Enlace con PR #18

Revisado commit cd966cb2983c1dce129136a2caef451a343d02fa, módulo credential_broker. No pertenece a PR #11/develop; no se copia ni importa. El daemon debe conservar Dispatch de Broker::redeem, vincular Access.credential.account/generation, Service::NativeProvider, Operation::Native(thread, request_sha256, max_tokens), job.run/scope/deadline/fence y policy_revision al journal y lease; no exponer locator/nonce. En Host::review_active_authentication: Journal::check_active_auth(generation, review), comparar identidad/profile/release/policy y Broker::revalidate(now, &dispatch, &fresh_live). En fault: Journal::fence_run exacto + Broker::interrupt(now, &grant); revocación acreditada, Broker::revoke_account; Unknown conserva hold hasta Broker::reconcile y evidencia física/efectos. Broker::finish exige ResultMetadata.tokens reportado, redaction_verified, effects_resolved y zero_additional_cost; no usar thread_total/last como total del run ni porcentaje como tokens. Broker actual in-memory; no registro/vault ni transacción durable. PR #18 intacta, bridge efectivo pendiente.

## Validación pendiente

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::wire_v2::quota
cargo test --locked -p ai-provider-gateway codex::wire_v2::requests
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Seis tests escritos, no ejecutados. CI anterior 48591992304 falló; Cargo.lock previamente ausente, no se modifica infraestructura compartida. Faltan fixtures de transporte con identidad y respuesta real.
