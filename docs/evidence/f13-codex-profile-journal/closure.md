# F13 — diario de propiedad de perfiles Codex


F13 diario local Codex: `codex::profile_journal` implementa archivo append-only con lease fs2 exclusivo, encabezado versionado/ID esperado, checksum encadenado, límites y sync_all por transición; reapertura conserva holds, generaciones y revocaciones, rechaza corrupción/truncado parcial, sin reparación/replay automático. Conecta contratos reserve/check_onboarding(Prepared), register(Registration + evidencia de registro central), selección explícita con snapshots frescos, acquire/check_run/release, revoke/fence/reconcile. No secretos, tokens, paths ni URLs en journal. Tombstones conservadores, no re-enrollment automático, no selección por cuota. Onboarding impide abort/reutilización tras handoff exitoso. Cinco tests de archivo/reapertura escritos, no ejecutados. Añade fs2 ya fijado en workspace, sin migraciones SQL ni cambios en PR #18/#24. No registry central, transacción cross-store, rollback-proof anchor, ACL/OS containment ni logout físico; el host debe aplicar exclusión a TODAS las rutas, reconciliar y verificar salida/registry. Ver docs/evidence/f13-codex-profile-journal/closure.md.

El archivo es un journal auxiliar específico de Codex, no segundo registro central de cuentas ni broker. Host elige ruta local canónica y ACL, crea/guarda ID de journal y verifica durabilidad del directorio antes de uso. No se asegura atomicidad entre el journal y el registro central; el registro debe mantener una reserva durable durante el handoff y cercar discrepancias. Los checksums detectan corrupción, no sustituyen autenticidad ni detectan rollback o truncado de registros completos; se requiere anclaje monotónico externo. El lease de archivo sólo coordina participantes que cooperan y no sustituye aislamiento del perfil. El estado revocado conserva holds hasta revisión de salida y efectos. Las pruebas ejercitan el diario con fixtures, no cuentas/procesos reales. Límites provisionales: 8 MiB, 16384 registros, 256 perfiles, observaciones de selección <=60s; no compactación/rotación automática. Los perfiles aparcados no pueden liberarse como si hubieran terminado: mantener hold hasta salida verificada. Falta integrar todas las rutas del supervisor, registro central/PR #18 y daemon; logout nativo separado pendiente. No se toca Claude.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway codex::profile_journal
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```
