# F11 laboratorio — Política de egress para acceso web

Desde raíz, una vez revisados toolchain y lockfile:

```sh
python scripts/validation/f11_fixture_contract.py
cargo test --locked -p ai-tool-broker --test web_policy
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

Diez pruebas Rust escritas: default Off y revocación por revalidación, scope y dominio exactos, URLs ambiguas, respuestas DNS mixtas y especiales, peer exacto, redirects, autorización separada DNS/GET, caps acumulados, configuración inválida y fingerprint contrastado con fixture Python. No hay DNS real ni acceso a Internet. El oráculo Python verifica sólo la serialización y digest de dos operaciones sintéticas y cuatro variantes, no ejecuta el código Rust.

## Secuencia de integración futura (no implementada)

1. Host autenticado crea `RemotePolicy` por conversación con allowlist y `Limits` explícitos; el usuario activa Internet local (independiente de descargas de modelos y proveedores). Datos remotos jamás pueden cambiar esto.
2. Para cada hop, obtener `dns_request` y pasarla al broker F05 con autorización efectiva. Sólo entonces resolver con resolvedor confiable y acotado. Revalidar policy antes de resolver; prohibir fallback y fugas de nombres internos.
3. `plan_hop` reevalúa URL, scope, toggle, redirects y todas las IP de la resolución. Obtener `Request` GET y autorización separada. Revalidar inmediatamente antes de usar; conectar únicamente a `peer` conservando TLS SNI y validación de hostname, sin proxies, redirección automática, resolución alternativa, credenciales ni cookies. Verificar peer efectivo. Nada de ello existe todavía.
4. Si el host decide admitir un redirect, resolver Location con parser auditado y aplicar de nuevo pasos 2–3 con contador monotónico. No delegar decisión en HTTP client. Un redirect relativo o ambiguo no es aceptado por este lab.
5. Mantener un `BodyBudget` por fetch completo. Cobrar bytes antes de almacenar/decodificar incrementalmente; no reiniciar entre hops. Imponer límites adicionales de headers, tiempo, conexión y memoria en el transporte. No dar autoridad a contenido extraído. Citas y extracción futura deben conservar URL final, integridad y alcance de F09.

El subconjunto actual rechaza HTTP, puertos explícitos, IP literales, IDN, IPv6 y nombres locales. No implementa preview localhost ni establece política definitiva de compatibilidad. Caps provisionales: 4096 bytes URL, 128 dominios, 32 respuestas IP, 10 redirects, 16 MiB de wire y 16 MiB de decoded como máximos de configuración; los presupuestos efectivos los establece el host. Ninguna conexión está permitida por este módulo aislado. `check_peer` no es una frontera de red; `Request` no es una autorización. Ver ADR-012 y D83–D90.
