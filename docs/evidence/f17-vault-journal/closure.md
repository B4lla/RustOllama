# F17 — diario de custodia de credenciales OS

SQL staged (no migración numerada): dos tablas de metadatos, índice único por slot activo y seis guards. Slot estable por scope/connector/account, locator/record/request opacos, revisión CAS, ventana, expiración token, estados Parking/Parked/Taking/Erasing/Uncertain/Retired. Historial inmutable de requests evita replay, un locator activo o incierto por slot, límites candidatos 4096 registros/16384 intents por owner. El journal no contiene access/refresh tokens, cadenas de cuenta, rutas ni URLs; sus referencias tampoco deben entrar en export/backup portable. No concede autenticación por UID, locator o hash. Requiere host autorizado y DB privada; los checks de esquema detectan ausencia parcial, no verifican contenido de triggers ni protegen contra escritor DB hostil.

Protocolo host: extraer Plan::journal_intent (mapear Operation y campos idénticos), confirmar usuario/autoridad actual, commit begin_vault_custody antes de efecto, verificar vault_fence_live y Plan::authorize_journaled con intent exacto mientras mantiene exclusividad, ejecutar worker OS, settle sólo tras readback/ausencia positivos, no exponer token recuperado antes de settlement. Callback síncrono debe usar comprobación realizada bajo el fence exclusivo; no abrir transacciones cruzadas ni hacer I/O OS en hilo UI. No conexión directa entre crates en esta rama, no implementación daemon; authorize bool antiguo sigue lab. Fallo/ack tarde/loss -> Uncertain, sólo purge revisada (no take), nunca replay de petición anterior; arranque tras quiescence explícita quarantine pending; invalidate slot conserva locator. No transacción OS+SQLite, si settlement falla host debe retirar token y reconciliar, no repetir. No remote revoke implícito. Al restaurar backup bloquear custodia hasta reconciliar el vault; no rehidratar journal antiguo como autoridad. No limpieza automática de tombstones.

Cuatro pruebas Rust escritas, no ejecutadas; sin prueba OS o integración daemon. Coordinar con PR #1 migrations/schema allowlists/owner lifecycle/backup, PR #18 broker; sin cambios en esas PR.

```sh
cargo generate-lockfile
cargo test --locked -p ai-persistence connector_vault_journal
cargo test --locked -p ai-tool-broker --features connector-vault-lab --lib connector_oauth::vault
```
