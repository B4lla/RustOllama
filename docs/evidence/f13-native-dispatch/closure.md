# F12b/F13 — despacho nativo por lease


F12b/F13 despacho nativo: `lifecycle::dispatch::CodexDispatch` reclama un lease exacto de Book/Pool, bloquea finish y compactación concurrentes, revalida cuenta/política antes de escrituras, exige mapping nativo revisado y un solo turn/start por admisión. Fallos ambiguos y respuestas inválidas ponen en cuarentena el run; ACK de interrupt no es terminal. Checkpoint de Book sigue obligatorio. Seis pruebas sintéticas nuevas escritas, no ejecutadas; sin dependencias ni migraciones. Claude SDK sigue bloqueado por A2 (API adicional 0 EUR). Falta host obligatorio sin bypass de APIs lab, esquema oficial fijado, transporte, autenticación, permisos nativos, journal, UI y aceptación. Ver `docs/evidence/f13-native-dispatch/closure.md`.

El host debe verificar asociación entre referencia protocolaria y NativeRef, serializar writes/revocación, comprobar evidencia independiente de idle y efectos, y llamar abort o supervisor/TTL al abandonar. Las APIs públicas del laboratorio aún permiten bypass: no es integración de producto. No se convierte CLI humana de Claude en bridge ni se autoriza gasto. F01b/c, F07a, F12a y versiones oficiales F13/F14 siguen pendientes.

## Pruebas escritas, no ejecutadas

```sh
cargo generate-lockfile
cargo fmt --all
cargo test --locked -p ai-provider-gateway --test sessions --test lifecycle --test compaction --test codex --test claude
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
cargo build --locked -p ai-provider-gateway
```
