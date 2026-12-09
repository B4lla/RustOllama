# F11/F11a/F11b — navegación y fetch

13 pruebas Rust escritas, no ejecutadas: DNS/GET/instance, redirects/caps/citations, SSRF policy/peer, loops, revocation, EOF/content, expiry/cancel, lazy host/cleanup, history, live policy, preview exacto, redirect quarantine, isolation/profile.

```sh
cargo test --locked -p ai-tool-broker --test browser_fetch --test web_policy
cargo test --locked -p ai-tool-broker
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No se conectó red ni se ejecutó navegador. No demuestra enforcement de egress, TLS/DNS, aislamiento, permisos, recursos, autenticación, WebView2 o integración. F11/F11a/F11b siguen abiertas.
