# Validación — entrega 0.0.1 / F00 parcial

## Resultado real de esta sesión

Entorno: Linux x86_64 en contenedor, no es hardware de referencia. Inventario local en `docs/evidence/environment-linux.txt`. Comprobación estructural en `docs/evidence/static-checks.txt`.

| Comprobación | Resultado |
|---|---|
| Plan original íntegro | PASS, comparación byte a byte |
| TOML workspace/lock/toolchain, dependencias locales | PASS, parser Python y resolución de rutas (no Cargo) |
| YAML CI, ejemplo JSON de protocolo | PASS, parseo estructural |
| `bash -n` de ambos scripts .sh | PASS |
| `bash scripts/environment.sh` | PASS, inventario del contenedor, no benchmark |
| `bash scripts/validate.sh` | BLOQUEADO, salida 127 por Cargo ausente; error explícito esperado |
| `cargo fmt`, `cargo clippy`, `cargo test`, `cargo build`, `cargo metadata`, CLI | NO EJECUTADOS; sin Rust/Cargo/rustup |
| Descarga toolchain | BLOQUEADA; `curl -I --connect-timeout 4 --max-time 8 https://static.rust-lang.org/dist/channel-rust-1.85.1.toml` devolvió error 6 (DNS) |
| CI Windows/Linux, PowerShell | NO EJECUTADOS |
| Spikes UI, runtime, RPC, secretos OS, proveedor, PTY, WebView | NO REALIZADOS |

12 tests Rust escritos (4 dominio, 3 IPC, 3 performance, 2 CLI); no se informa ningún resultado de test Rust. Lockfile manual provisional, no validado por Cargo; rustfmt y clippy pueden requerir correcciones al disponer de toolchain. Sin métricas de rendimiento, capturas ni compatibilidad afirmada. No hay repositorio Git inicializado ni commit, solo entrega ZIP. No se han usado cuentas, modelos, credenciales ni código de terceros.

## Reproducción

Ver README y `scripts/validate.*`. Para cierre F00 usar Windows y Linux reales, resultados de CI, documentación individual de dependencias y ADR-001 con resultados comparables. Los comandos de fases futuras en PLAN.md siguen siendo objetivos. `SHA256SUMS` contiene hashes de todos los archivos de entrega excepto sí mismo; comprobar tras extraer (`sha256sum -c SHA256SUMS` en Linux; `Get-FileHash -Algorithm SHA256` en PowerShell).
