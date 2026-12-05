# Validación — 0.0.2 / F01 parcial

Entorno Linux del contenedor, no hardware objetivo. F00 permanece abierta; evidencia anterior archivada en `docs/evidence/f00/VALIDATION.md` y archivos F00 originales.

| Comprobación | Resultado real |
|---|---|
| Plan original íntegro | PASS (comparación byte a byte; SHA en evidencia) |
| Manifests TOML / rutas / referencias workspace / sintaxis shell | PASS (parser Python y bash -n, no Cargo) |
| Migración y SQL seleccionadas de Rust | PASS, SQLite 3.46.1 mediante Python: WAL, STRICT, constraints, jerarquía, herencia, journal y aislamiento lógico, rollback/recovery, VACUUM INTO y restauración SQL |
| `scripts/validate.sh` | BLOQUEADO (127; Cargo ausente) |
| Rust/SQLx, fmt/clippy/tests/build, daemon y CLI | NO EJECUTADOS; sin Rust/Cargo/rustup, nuevo lockfile no generado |
| Windows/Linux CI, pruebas cross-process/ACL y crash real | NO EJECUTADOS |
| UI, IPC autenticado, latencias, consumo | NO IMPLEMENTADOS / NO MEDIDOS |

Las pruebas SQLite son reales pero ejecutan SQL desde un adaptador independiente; no verifican Rust, SQLx, `fs2`, TempPath, flags del daemon o Windows. No se informa un solo test Rust aprobado. Se añadieron 9 pruebas Rust (8 persistencia, 1 daemon; una condicionada Unix) a las 12 previas. Antes de validar se debe generar Cargo.lock real, revisar dependencias y ejecutar cargo fmt; código no formateado con rustfmt en este entorno. Las versiones son candidatos exactos y no cuentan como auditoría de dependencias. No existe repo/commit asociado.

## Evidencia reproducible

- `python scripts/validation/sqlite_contract.py` (solo comprobación de desarrollo); salida `docs/evidence/f01/sqlite-contract.txt`.
- `docs/evidence/f01/static-checks.txt` y `rust-validation.txt`.
- `cargo generate-lockfile`, `cargo fmt --all`, `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`; instrucciones detalladas en README.
- Validar daemon con comandos README, segundo proceso, Ctrl+C, reinicio tras kill, estado sin replay, rutas no autorizadas, disco lleno y restauración. Completar matriz de hardware y ADR-001 antes de cerrar fases.

## Integridad

`SHA256SUMS` cubre los archivos del ZIP salvo sí mismo. Desde raíz extraída: `sha256sum -c SHA256SUMS` (Linux). En PowerShell, `Get-FileHash -Algorithm SHA256 <archivo>` y comparar. Los hashes no sustituyen firma ni acreditan compilación.
