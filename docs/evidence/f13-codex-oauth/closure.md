# F13 — alta OAuth de Codex, contrato del host


F13 Codex OAuth onboarding: `wire_v2::auth::Attempt` añade contrato separado de login browser oficial (`account/read`, `account/login/start` tipo chatgpt, `account/login/completed`, `account/login/cancel`, relectura account), exige perfil nuevo vacío y exclusivo, revisión local, confirmación explícita de inicio y navegador, IDs exactos, TTL, revocación y validación de issuer/URL por host. `account/updated` no acredita login; identidad/workspace routing y Subscription sin gasto verificados por host. Receipt sin secretos para futuro registro central; no es grant de PR #18 ni autorización de inferencia. Siete tests escritos, no ejecutados; sin deps/migraciones nuevas. No launch real del proceso de alta, navegador/host real, vault, logout, device code, cambio de cuentas ni conexión efectiva con broker; requiere proceso/registry/auth config dedicados, cierre/reconciliación y bootstrap fresco. Sólo Codex; Claude PR #24 no modificada. Ver docs/evidence/f13-codex-oauth/closure.md.

Fuente fijada: https://github.com/openai/codex/tree/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/app-server-protocol/schema/typescript/v2
Issuer revisado: https://github.com/openai/codex/blob/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/login/src/server.rs

El host principal debe lanzar un proceso exclusivo de alta (no el Process de inferencia que exige cuenta ya revisada), validar initialize, asignar RPC siguiente sin colisión y controlar el perfil y configuración oficial. El contrato no extrae, recibe ni exporta tokens; la URL es transitoria y sólo se entrega al callback de navegador tras revisión y confirmación. Debe validarse con un parser real, redirect y configuración antes de abrir. Un error/timeout/cancelación requiere cleanup y reconciliación; no hay reintento ni fallback API. Antes de registrar la cuenta el host debe revisar autoridad efectiva, workspace routing y configRequirements/read, detener el proceso de alta y persistir la generación en el registro; la siguiente inferencia requiere bootstrap nuevo. PR #18 modela operación NativeProvider sobre credential ya registrada, no onboarding; no se importa ese módulo aún no integrado ni se crea otro broker. El receipt no es una credencial, prueba criptográfica ni permiso de delegación. Los callbacks deben ser confiables, síncronos y acotados, no aceptar claims de IPC. Proyección manual parcial, no compatibilidad real demostrada.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```
