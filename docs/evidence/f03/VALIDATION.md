# Validación — 0.0.4 / F03 laboratorio CAS

F00, F01, F02 y F03 permanecen abiertas. Se prepara F03 como laboratorio sin consumidor runtime, sin conexión al daemon, sin afirmar cierre de dependencias. Se preserva el plan V6 original y todos los archivos previos. Los caps, formato CAS y dependencia sha2 son candidatos técnicos; las decisiones de producto pendientes se registran en D27–D32 y ADR-004.

| Comprobación | Resultado real |
|---|---|
| Plan V6 byte a byte; rutas de entrega anterior | PASS |
| TOML, rutas de miembros/dependencias locales, objetivos binarios, JSON y sintaxis shell | PASS estático |
| Pruebas SQL previas independientes de Rust | PASS, SQLite 3.46.1 vía Python; no valida el nuevo CAS |
| Conteo de tests Rust | 48 declaraciones, 14 nuevas (3 metadata, 11 CAS), incluida una nueva prueba condicional Unix; no ejecutadas |
| `bash scripts/validate.sh` | BLOQUEADO (127): no Cargo |
| Compilación, fmt, clippy, tests, lockfile vigente, CI | NO EJECUTADOS; sin Rust/Cargo |
| GGUF real, SHA Rust, dedup/cancelación, cuota, lock y corrupción | CÓDIGO Y TESTS ESCRITOS, NO EJECUTADOS |
| Windows ACL, crash, disk-full, memoria/tiempo, durabilidad | NO VALIDADO |
| F03 descarga/reanudación, catálogos, leases, GC, pins, rollback, carga real | NO IMPLEMENTADOS |

El lector compartido conserva la API de cabecera de F02. El nuevo parser se limita a metadata parcial GGUF v2/v3 little-endian; las fixtures no representan modelos completos. No se han importado modelos reales, medido RAM, descargado binarios ni iniciado redes. Los hashes de entrega comprueban integridad del ZIP, no ejecución del código SHA-256 Rust. No se ha generado un lockfile ni commit ficticios. La validación 0.0.3 se conserva en `docs/evidence/f02/VALIDATION.md`.

## Cómo probar

1. `cargo generate-lockfile` y revisar resolución/MSRV; `cargo fmt --all`; `cargo test --workspace --locked`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo build --workspace --release --locked`.
2. `cargo test --locked -p ai-gguf-format -p ai-model-store` y `cargo run --locked -p ai-model-store --bin model-store-probe -- --help`. Comandos reales del código escrito, ejecución aún pendiente.
3. Seguir `docs/model-store-lab.md` con dos GGUF licenciados, checksum, cuota, lock, archivos grandes y pruebas de fallos. Mantener raíz privada y no usar con consumidores del runtime. Los tags sólo se crean; no se borran blobs. No confundir la cuota de blobs con capacidad de disco total.
4. Resolver F00/F01/F02 antes de integrar CAS, concluir F03 según PLAN.md. `PENDIENTE.md` separa desarrollo y validación; `DECISIONES_PENDIENTES.md` conserva incógnitas anteriores y nuevas.

Evidencia: `docs/evidence/f03/static-checks.txt`, `sqlite-contract.txt`, `rust-validation.txt`. `SHA256SUMS` cubre todos los archivos salvo sí mismo; verificar con `sha256sum -c SHA256SUMS` desde la raíz extraída.
