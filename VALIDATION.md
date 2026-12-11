# Validación — 0.0.51 / F01 ventanas persistentes

**Desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python de validación o SQLite. Sólo edición, revisión estática, control de versiones e integridad de distribución.

| Bloque | Evidencia actual |
|---|---|
| Persistencia de ventanas y guards | 3 pruebas Rust nuevas, 3 pruebas SQL independientes nuevas; no ejecutadas |
| Supervisor con timer | 1 prueba de subproceso nueva; no ejecutada |
| Migraciones/compatibilidad | Matriz legacy ampliada a v11, fixtures de esquema/manifiesto/inventario actualizados; no ejecutados |
| Entrega | Git local, diff, manifiesto SHA-256 |

La evidencia histórica de 0.0.50 se conserva en `docs/evidence/f01-maintenance-windows/validation-0.0.50.md`; no certifica el estado actual. No hay Cargo.lock vigente; toolchain y resolución pendientes. Ver `docs/evidence/f01-maintenance-windows/closure.md` y ADR-053. No se declara ninguna fase cerrada. Sin nuevas dependencias externas.

### F14 CLI humano

12 pruebas de contrato `cargo test --locked -p ai-provider-gateway --test claude_manual` escritas, no ejecutadas. Sin cuenta real, CLI, PTY o evidencia de liberación física. Ver `docs/evidence/f14-claude-manual/closure.md`.


### F14 supervisor humano

7 pruebas adicionales escritas (19 acumuladas), no ejecutadas. Sin backend nativo ni cuenta. Ver docs/evidence/f14-claude-supervisor/closure.md.


### F14 preflight físico

8 pruebas escritas (27 acumuladas), no ejecutadas; una Unix-only. Sin spawn o login, lockfile pendiente. Ver docs/evidence/f14-claude-native-preflight/closure.md.


### F14 supervisor durable

8 pruebas nuevas escritas (35 acumuladas), no ejecutadas. Sin backend físico ni proveedor. Ver docs/evidence/f14-claude-durable-supervisor/closure.md.


### F14 registro v2

5 pruebas adicionales escritas (40 acumuladas), no ejecutadas. Sin backend físico. Ver docs/evidence/f14-claude-review-recovery/closure.md.


### F14 recibos persistentes

6 pruebas nuevas escritas (46 acumuladas), no ejecutadas. Sin backend físico. Ver docs/evidence/f14-claude-process-receipts/closure.md.


### F14 identidad física Linux

7 pruebas nuevas activas Linux, 2 en no-Linux, no ejecutadas. Sin spawn o release físico. Ver docs/evidence/f14-claude-os-identity/closure.md.


### F14 Windows observation

4 new test functions written, not run; 58 cumulative across platform variants. Windows feature and third-party dependency unvalidated. Ver docs/evidence/f14-claude-windows-observation/closure.md.


### F14 Windows Job lab

3 native test cases and 1 ignored fixture written, not run. 62 test functions cumulative including variants and fixture. No production backend; dependency audit/build pending. Ver docs/evidence/f14-claude-windows-job/closure.md.


### F14 Windows atomic lab

6 new active tests + ignored fixture written, not run; 69 total functions incl. platform variants/fixtures. No real provider launch. Ver docs/evidence/f14-claude-windows-atomic/closure.md.


### F14 two-stage supervisor

8 additional tests written (77 total incl. platform variants/fixtures), not executed. No production Platform. Ver docs/evidence/f14-claude-staged-supervisor/closure.md.


### F14 native staged fixture bridge

3 additional Windows opt-in tests written, not run; 80 cumulative functions including variants/ignored fixtures. No production provider backend. Ver docs/evidence/f14-claude-native-supervisor-bridge/closure.md.


### F14 human terminal boundary

6 new tests written (86 cumulative incl. platform variants/fixtures), not executed. No physical PTY or production terminal enforcement. Ver docs/evidence/f14-claude-human-terminal-boundary/closure.md.


### F14 live surface

10 new tests written (96 cumulative including platform variants/fixtures), not executed. No ConPTY or CLI execution. Ver docs/evidence/f14-claude-live-surface/closure.md.


F14 configuration review inventory and optional preflight written; no real discovery, config mutation or provider invocation. See docs/evidence/f14-claude-config-review/closure.md. Nine tests written, not run.


F14 A2 capability catalogue written: native human support vs unknown/unsupported/blocked, no automation or measured telemetry. Six tests written, not run. See docs/evidence/f14-claude-capability-policy/closure.md.


F14 account authorization pin and strict route dispatcher written; no actual authority, physical terminal, provider calls or product router. Eight account tests written, not run. See docs/evidence/f14-claude-authorization-dispatch/closure.md.

F14: replay acotado del dispatcher, revocación durante creación suspendida y catálogo invalidado de forma irreversible por worker; diez pruebas adicionales escritas, no ejecutadas.


F14 daemon-worker session control written; seven additional tests not run. No IPC/daemon registration or real terminal. See docs/evidence/f14-claude-daemon-session-control/closure.md.


F14 versioned Claude-specific IPC payload adapter written; seven mock tests not executed. No authenticated listener or daemon registration. See docs/evidence/f14-claude-ipc-wire/closure.md.

F14 IPC: three more tests written for account/epoch grant binding, status expiry and cross-worker rejection; ten total in this phase, not executed.

F14 framed local worker ownership: six mock transport tests written, not executed. No OS listener, daemon registration, real authority or CLI. See docs/evidence/f14-claude-framed-worker/closure.md.

F14 Linux human endpoint: three native local socket test functions written, not executed; no real daemon registration or consent broker. See docs/evidence/f14-claude-linux-endpoint/closure.md.

F14 worker recovery/time follow-up: two mock tests written, not executed. See docs/evidence/f14-claude-linux-endpoint/recovery.md.

F14 profile catalogue: four persistence/identity tests written, not executed. No real login/daemon/UI. See docs/evidence/f14-claude-profile-catalog/closure.md.

F14 profile selection: four additional test functions written, not executed. See docs/evidence/f14-claude-profile-catalog/selection.md.

F14 profile staging recovery: four test functions written, not executed. See docs/evidence/f14-claude-profile-catalog/staging.md.

F14 daemon profile maintenance: three integration test functions written, not executed. See docs/evidence/f14-claude-profile-catalog/daemon.md.

F14 IPC review binding: three mock tests written, not executed. See docs/evidence/f14-claude-ipc-wire/review-binding.md.

F14 typed IPC client: four mock tests written, not executed. See docs/evidence/f14-claude-ipc-wire/client.md.

F14 profile provisioning: three tests written, not executed. See docs/evidence/f14-claude-profile-catalog/provision.md.

F14 executable-level Linux acceptance: two integration test functions written, not executed. Run cargo test -p ai-daemon --features claude-profile-lab --test claude_profile_lifecycle. See docs/evidence/f14-claude-profile-catalog/acceptance.md.

F14: branch-specific native diagnostic workflow defined, not executed or passed. Cargo.lock absent at parent, no local rustc/cargo (rustup download DNS failure). Candidate lockfile artifact not accepted until reviewed. See docs/evidence/f14-claude-profile-catalog/ci.md.

F14 actual CI run 48831582392 on 6dea8a6: Linux core 59+93 passed, IPC 62 passed, daemon 14 passed/7 failed (all five profile tests passed); Windows core 55+88, custody 64 passed/2 ignored, build passed. Fix synchronous UID and add regression test; not yet rerun. See docs/evidence/f14-claude-profile-catalog/ci-first-run.md.

F14 run 48832143352, source a794d98: Linux diagnostics fully passed, including profile acceptance 2, daemon unit 21, UID regression 1, core/IPC 59+93+62; Windows job success: test result: ok. 55 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.78s | test result: ok. 88 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.43s | test result: ok. 64 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 1.96s Candidate Cargo.lock SHA-256 9fcebc97f059a5e8ebf5d687017ac7fc3d894ac4e3331e39bb6e7ea04198eff8 reviewed and added. Full workspace CI on tracked lockfile remains pending. See docs/evidence/f14-claude-profile-catalog/ci-locked.md.

F14 Linux socket client implementation added; no compilation/tests requested or executed in this increment. See docs/evidence/f14-claude-ipc-wire/linux-client.md.

F14 Linux daemon service composition added; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/daemon-service.md.

F14 startup recovery service and explicit stale socket maintenance implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/startup-recovery.md.

F14 Windows named-pipe I/O adapters implemented; no build/tests run by request. Concrete ACL/token verifier pending. See docs/evidence/f14-claude-ipc-wire/windows-pipe.md.

F14 retired home fence code added (catalog v2); no builds/tests executed by request. See docs/evidence/f14-claude-profile-catalog/retired-homes.md.

F14 native path hardening implemented; no tests/build executed by request. See docs/evidence/f14-claude-profile-catalog/native-paths.md.

F14 ephemeral terminal screen implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/terminal-screen.md.

F14 Linux PTY transport implemented; no tests/build or lockfile resolution executed by request. See docs/evidence/f14-claude-ipc-wire/linux-pty.md.

F14 local terminal Panel adapter implemented; no builds/tests executed by request. See docs/evidence/f14-claude-ipc-wire/local-terminal-panel.md.

F14 Linux cgroup custody primitive implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/linux-cgroup.md.

F14 cgroup journal correlation and read-only historical observation implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/cgroup-journal.md.

F14 scoped supervisor custody journal integration implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/supervisor-custody.md.

F14 single-use cgroup launch capability and PTY stdio ownership implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/launch-custody.md.

F14 Linux platform composition implemented; no tests/build executed by request. Atomic launcher remains unimplemented. See docs/evidence/f14-claude-ipc-wire/linux-platform.md.

F14 supervisor local typed terminal action path implemented; not compiled/tested by request. See docs/evidence/f14-claude-ipc-wire/local-supervisor-input.md.

F14 local daemon terminal event routing and Linux composition helper implemented; not compiled/tested by request. See docs/evidence/f14-claude-ipc-wire/local-daemon-input.md.

F14 process-pinned broker implemented; no builds/tests executed by request. See docs/evidence/f14-claude-ipc-wire/process-pinned-broker.md.

F14 pinned broker/service composition and revocation lifecycle implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/broker-service-lifecycle.md.

F14 deferred nonblocking approval routing implemented; no builds/tests executed by request. See docs/evidence/f14-claude-ipc-wire/deferred-approval.md.

F14 terminal failure cleanup, coherent status flags and deferred-approval regression code added. No tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/terminal-failure-cleanup.md.

F14 retained pidfd process observation implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/pidfd-custody.md.

F14 bounded VT editing and cursor modes implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/vt-screen-editing.md.

F14 retained Windows IPC peer process and local terminal route implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/windows-retained-peer.md.

F14 journal handle fencing and native path checks implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/journal-handle-fence.md.

F14 profile metadata publication fencing implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/catalog-publication-fence.md.

F14 release receipt retention and native resume/stop fencing implemented; no tests/build executed by request. See docs/evidence/f14-claude-ipc-wire/release-receipt-retention.md.

F14 declared config options and conservative billing/permission checks implemented; not compiled/tested by request. See docs/evidence/f14-claude-ipc-wire/declared-config-options.md.

F14 offline account settings inspection command implemented; not compiled/tested by request. See docs/evidence/f14-claude-ipc-wire/profile-config-inspection.md.
