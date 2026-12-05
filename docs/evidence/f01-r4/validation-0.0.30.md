# Validación — 0.0.30 / F00-R3 + F01-R3

F00–F25 siguen abiertas. PLAN.md V6 y la resolución aprobada R2 D01–D211 se conservan íntegros. D212–D222 continúan abiertos. No se ha compilado ni ejecutado Rust; esta entrega contiene código de desarrollo, no un release usable.

| Comprobación | Resultado real |
|---|---|
| Baseline 0.0.29 | PASS: SHA256SUMS, Git fsck, develop limpia, sin remotos |
| Regresiones independientes | PASS: 17 scripts Python (16 previos y 1 nuevo) |
| Nuevo contrato IPC | PASS: 4 pruebas independientes, referencia Python protobuf 6.33.6 y kernel SO_PEERCRED Linux (mismo UID, distinto UID, socket privado y bind ocupado) |
| Rust | 12 tests nuevos escritos: 6 control, 4 UDS, 2 daemon; NO EJECUTADOS |
| Rust toolchain, Prost, Tokio net, Cargo.lock | BLOQUEADO: Cargo/rustc ausentes; Cargo.lock ausente. Pin Prost candidato sin resolver. No se han descargado dependencias. |
| Windows Named Pipe/ACL, binding owner, replay y jobs reales, supervisor, A4/A5 | PENDIENTES |
| Release | BLOQUEADA: 84 gates sin aceptación; lockfile ausente |

## Reproducción

1. `python -B scripts/validation/f00_diagnostic_contract.py` (el test kernel de UID distinto sólo se ejecuta en entorno root aislado con capacidad de cambiar UID de un hijo temporal; no requiere ni modifica cuentas OS; la prueba protobuf requiere opcionalmente Python protobuf).
2. `for f in scripts/validation/*.py; do python -B "$f" || exit 1; done`
3. `git fsck --full`; `sha256sum -c SHA256SUMS`; `python -B scripts/release_preflight.py` (exit 1 indica diagnóstico válido, release bloqueada).
4. Resolver Rust y revisar Cargo.lock, licencias y MSRV: `cargo generate-lockfile`, `cargo metadata --locked --format-version 1`, `cargo fmt --all -- --check`, `cargo test --locked -p ai-ipc -p ai-daemon`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo build --workspace --release --locked`.
5. En Linux nativo, seguir los comandos `serve-ipc`, `ipc-ping`, `ipc-status` del README con un directorio temporal privado y sin datos sensibles. Verificar timeout, Ctrl+C, lock offline y proceso matado; no retirar socket vivo. En Windows, comprobar que el modo diagnóstico falla sin abrir un transporte de sustitución.

Evidencia independiente: `docs/evidence/f00-r3/independent-validation.txt`. Historial de 0.0.29 conservado en `docs/evidence/f01-r3/validation-0.0.29.md`. Los tests Python no prueban Prost ni Tokio ni la aplicación compilada. El deadline de 5 s es candidato; cap diagnóstico 4 KiB, idle 60 s del listener únicamente. La identidad same-UID no autoriza recursos lógicos, no es sandbox ni prueba de seguridad completa. El directorio es explícito y confiable, sin NAS/cloud, sin datos sensibles. No hay acceso a cuentas, firewall, instalación, remoto ni push. No se ha alterado el plan V6.
