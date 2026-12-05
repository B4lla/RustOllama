# Validación — 0.0.3 / F00c-F02 laboratorio

F00 y F01 permanecen abiertas. El probe se prepara aisladamente para obtener evidencia de F00c; no se ha integrado F02 en el producto. No se ha compilado ni ejecutado Rust. No se ha ejecutado inferencia, no hay mediciones de GPU/CPU ni versión upstream seleccionada. No hay nueva información sobre hardware real.

| Comprobación | Resultado real |
|---|---|
| Plan original íntegro | PASS (comparación byte a byte; hash en evidencia) |
| Manifests TOML / rutas workspace / JSON de benchmark / sintaxis shell | PASS estático, sin Cargo |
| SQLite F01, prueba SQL independiente | PASS (repetida con SQLite real mediante Python) |
| Documentación de llama-server | Consultada rama master mutable; no equivale a commit fijado ni auditoría de compatibilidad/licencias |
| `scripts/validate.sh` | BLOQUEADO (127; Cargo ausente) |
| Rust tests, fmt, clippy, release build y CI | NO EJECUTADOS; sin Rust/Cargo/rustup; lockfile vigente no generado |
| llama-server, llama-bench, GGUF, CUDA | NO EJECUTADOS; no instalados / sin modelo ni hardware objetivo |
| Seguridad, cancelación, limpieza de procesos, SSE real, uso de tokens | CÓDIGO ESCRITO; ejecución real pendiente |
| API de producto, integración daemon/IPC, pool/LRU, recursos | NO IMPLEMENTADOS |

Se añadieron 13 pruebas Rust (5 perfil/entrada, 1 cabecera, 7 SSE) a las 21 previas. Son pruebas escritas, no aprobadas. Los tests del parser emplean eventos sintéticos y no prueban comportamiento upstream. No se ha generado un Cargo.lock ficticio. Pins y límites defensivos del laboratorio provisionales, revisar antes de integrar. La evidencia F01 anterior permanece en `docs/evidence/f01/VALIDATION.md`. No se ha creado un Git commit.

## Cómo validar

1. `cargo generate-lockfile` (revisar resolución y MSRV), `cargo fmt --all`, `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
2. `cargo test --locked -p ai-runtime -p ai-runtime-llamacpp` para el nuevo código; `cargo run --locked -p ai-runtime-llamacpp --bin llama-probe -- --help`.
3. Seguir `benchmarks/LOCAL_RUNTIME.md`: identificar versión y licencia, `llama-bench` previo, ejecución real CPU/CUDA, evidencia de placement y memoria, pruebas negativas de red/seguridad/cancelación. No usar datos sensibles; falta ACL Windows y ownership socket, control egress, terminación árbol y recuperación de huérfanos. El uso de `--n-gpu-layers` no demuestra CUDA. No se declaran cifras de rendimiento.
4. Resolver los gates F00/F01 y después integrar el supervisor, la API y el model manager de F02. El probe no sustituye los gates. Ver `PENDIENTE.md` y `DECISIONES_PENDIENTES.md`.

Evidencia: `docs/evidence/f02/static-checks.txt`, `sqlite-contract.txt`, `rust-validation.txt`. `SHA256SUMS` cubre el ZIP salvo sí mismo: `sha256sum -c SHA256SUMS` desde raíz extraída. Los hashes no sustituyen firma, compilación ni validación de seguridad.
