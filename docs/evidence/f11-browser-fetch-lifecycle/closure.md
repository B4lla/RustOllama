# F11/F11a/F11b — navegación y fetch

16 pruebas Rust escritas, no ejecutadas: DNS/GET/instance, redirects/caps/citations, SSRF policy/peer, loops, revocation, EOF/content, expiry/cancel, lazy host/cleanup, history, live policy, preview exacto, redirect quarantine, isolation/profile.

```sh
cargo test --locked -p ai-tool-broker --test browser_fetch --test web_policy
cargo test --locked -p ai-tool-broker
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No se conectó red ni se ejecutó navegador. No demuestra enforcement de egress, TLS/DNS, aislamiento, permisos, recursos, autenticación, WebView2 o integración. F11/F11a/F11b siguen abiertas.

Endurecimiento: Intent expone URL exacta y revalida approval expiry durante efecto; revalidate permite detectar revocación del broker antes de continuar. Browser revalidate comprueba modo/target y autoridad viva, conserva identidades de host retiradas dentro de pool y cuarentena ante reuse. Tres pruebas adicionales escritas, no ejecutadas. El adapter debe invocar revalidate y garantizar parada física/atomicidad de revocación con transporte; no garantía OS ni persistencia.
