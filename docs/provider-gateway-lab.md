# Gateway multiproveedor F12 — laboratorio sin I/O

El nuevo crate `ai-provider-gateway` utiliza los tipos de identidad, `Support`, `Version` y `Observation` existentes en `ai-domain`. No modifica el runtime local, el daemon ni el harness F06. Su consumidor previsto es el futuro gateway con adapters F13/F14; hoy sólo hay contratos y tests sintéticos. Ningún adapter ni credencial se instala, inicia o lee. No representa compatibilidad con Codex, Claude ni otro proveedor.

## Flujo y garantías del contrato puro

1. El host autenticado aporta `Selection`, `AccountSnapshot` exacto para owner/workspace/proyecto opcional/chat, y `Negotiated` para la misma cuenta y modelo. `Binding::admit` exige cuenta activa, vigencias explícitas, soporte afirmativo del modo y contrato V1. `Unknown` es distinto de `Unsupported`, pero ambos bloquean un modo no confirmado. La versión V1 es interna; la versión del proveedor se tendrá que verificar y registrar mediante la revisión negociada. Los IDs son referencias opacas internas, no tokens ni nombres de proveedor. Los esfuerzos son referencias de cada negociación; no hay escala numérica común.
2. El binding fija selección, capabilities, esfuerzos, revisión, billing y caducidades. Elige un único propietario del harness: local/host para inferencia o proveedor para agente nativo. `revalidate` comprueba snapshots actuales exactos antes de un nuevo efecto; no concede permiso, autentica ni realiza efectos. El host debe detectar revocaciones concurrentes y usar reloj confiable. Un cambio incluso de vigencia invalida esta comparación estricta de laboratorio; falta la política segura de renovación y reanudación. El límite de 32 esfuerzos es provisional.
3. `ThreadBinding` liga un thread a un binding; la comprobación de reutilización rechaza cualquier cambio. Un handoff requiere otro ID de thread y referencia a revisión del contexto; no copia historial, KV ni payloads. Esto no prueba que exista el thread previo, que la revisión autorice transferencia cloud o que el nuevo ID no exista: el futuro host debe garantizarlo de forma durable. No hay resume/fork real.
4. `Run::new` vuelve a comprobar snapshots vigentes, conserva su thread inmutable y no se modifica al seleccionar otra cuenta. `accept` rechaza otro run/thread/scope/cuenta/modelo/revisión/versión, gaps, replays y eventos posteriores al terminal; el cap defensivo es 65.536 eventos normalizados por run. El consumidor debe suministrar secuencia ordenada y resolver recuperación, backpressure, terminal perdido y correlación con eventos nativos. Se guardan sólo estado, último número y última observación de uso. Los eventos de tools/diffs/approvals del proveedor no se admiten en un stream de inferencia; son referencias de lectura, no despachos, permisos ni ejecución. El host mantiene su harness independiente. No hay payload de razonamiento privado ni texto bruto en el contrato; las referencias no sustituyen redacción en origen ni validación de evidencia.
5. Cancelar pasa a `CancelRequested` sólo si está negociado; no equivale a cancelación efectiva. Se puede observar finalización normal si ganó la carrera. `Cancelled`, `Completed` y `Failed` son estados terminales aportados por el adapter confiable; no hay transporte ni cancelación de procesos. Una revocación no debe impedir recibir evidencia terminal; el host debe detener efectos futuros.
6. `UsageReport` mantiene billing y observaciones de tokens input/output/total sin sumar, inferir costes o convertir Unknown a cero. Se conserva el último informe recibido, no un acumulado ni un total definitivo. `RateWindow` conserva bucket/unidad internos, límite/remaining/reset y evidencia; verifica atribución de scope, cuenta, billing y revisión. No agrega buckets ni infiere cuotas de suscripción con tokens. Reset es un instante Unix ms si está expuesto. No hay facturación, scheduler, persistencia de telemetría ni cuota aplicada.

## Pruebas y reproducción

Después de resolver toolchain/lockfile y revisar MSRV:

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway --test gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```

16 tests sintéticos escritos: capacidades desconocidas, selección de harness, scope y cuenta exactos, caducidad/revocación, contrato/modelo, esfuerzos, nueva sesión al cambiar de cuenta, revalidación de arranque, correlación y replay, tool events, uso/billing, cancelación y cuotas. No se han ejecutado Rust ni adapters simulados completos. Regresiones independientes anteriores no prueban este crate. No hay pruebas con cuentas reales.

## Gate

F01/F06/F07 siguen abiertas. No integrar el producto hasta superarlas. F12a (Credential Broker) y F12b (sesiones híbridas) requieren gates adicionales. Ver ADR-013 y D91–D98. El laboratorio no permite iniciar F13/F14 de producto ni certifica que un SDK, plan o modalidad de autenticación esté permitido.

## F12a/F19e — broker central de operaciones

`credential_broker::Broker` admite sólo operaciones tipadas, con `CredentialRef` opaco (no secreto), identity node/cert/epoch, job/scope/run/revision/fence/deadline, account, target/policy/limits exactos y evidencia host. Git se ejecutará en principal con registry y CLI/GCM/SSH local; no helper genérico para workers, URLs o shell arbitrarios. Push requiere precondición exacta y confirmación adicional. Native provider central requiere binding/thread exactos y live AccountSnapshot/Negotiated, modo agente nativo de suscripción permitido por host, cero coste adicional; no API ni billing unknown. `review/issue/redeem` consume grant de correlación (nonce host, epoch/incarnation/id/audience/TTL), no bearer token ni credencial del servicio. Host autentica peer y usuario, persiste intent y verifica target/args/egress/policy/vault antes de dispatch; sin permisos reales. `revalidate` antes de continuar, revocation/expiry/interrupt desconocidos retienen account/job hasta reconciliación, no auto replay. Resultado metadata hash/bytes/tokens, exige redaction y cleanup host; audit sin payload. No secretos, vault, transporte, autenticación, procesos ni datos reales. A2 mantiene presupuesto adicional cero; no se presupone que los términos permitan delegación. Local jobs sin secretos quedan fuera del broker.

```sh
cargo test --locked -p ai-provider-gateway --test credential_broker --test gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Endurecimiento: revocación latched por AccountKey independiente del locator/generation; mapping de locator a cuenta/servicio y generación monotónica durante epoch, incluso tras completar; observación live monotónica y evidencia nueva para extender lease; finish revalida autoridad antes de aceptar resultado. Gate A2 global conservador: una operación nativa activa o incierta impide otras cuentas nativas hasta reconciliar, sin bloqueo de Git independiente. Cuatro pruebas adicionales escritas, no ejecutadas. El host debe autenticar identidad nativa (aliases internos no son identidad real), persistir latches y asegurar cero coste en el adapter oficial. No mide ni garantiza facturación real.
