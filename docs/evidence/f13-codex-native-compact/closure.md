# F13a — compactación nativa Codex


F13a Codex compact nativo: wire_v2::compact proyecta thread/compact/start exacto, ACK vacío no terminal, contextCompaction item start/completed y turn completed correlacionados; notificación legacy sólo informativa. Process::compact_pinned toma exclusivamente lease Book admitido en proceso aparcado, exige revisión nueva y Gate manual confirmado, usa timeout total y mantiene latch en cancelación; no dispatcher ordinario ni RPC arbitrario, sin configuración automática. Gate completo requiere revisión host independiente de contexto/idle/efectos y Book checkpoint nuevo antes de aparcar; IDs RPC/turnos se conservan, tokens acumulados no usados como ocupación. Seis tests escritos, no ejecutados. Sin deps/migraciones; contrato Gate compartido y Claude intactos. Perfil provisional sólo mantenimiento manual de proceso aparcado; no ejecución automática ni config de umbral, ni prueba real. Ver docs/evidence/f13-codex-native-compact/closure.md.

Fuente exacta: https://github.com/openai/codex/tree/3ce49efb2151da65cd03d45b6ba46441b7edcfcd/codex-rs/app-server-protocol/schema/typescript/v2

Tipos revisados: ThreadCompactStartParams, ThreadCompactStartResponse, ContextCompactedNotification (deprecated), ThreadItem, TurnCompletedNotification, ThreadStatusChangedNotification. Se usa una proyección estricta de ACK, inicio/cierre de item contextCompaction y terminal completado. Otros eventos y fallos se consideran ambiguos; falta validar orden y cobertura contra un ejecutable oficial. La operación sólo se admite manualmente sobre el mismo worker y hilo previamente aparcado con checkpoint, lease nuevo, revisión de identidad/configuración y aprobación Gate; no concede ejecución de herramientas ni cambia el umbral. El host debe verificar de forma independiente la ocupación real si está disponible, estado de sesión, ausencia de efectos y checkpoint persistido; un ACK, notificación legacy o estadística de tokens no demuestra reducción. Se conserva el bloqueo de Gate para resultados no medidos/no reducción. Si falla el checkpoint después de terminar Gate se cerca el worker exacto; Gate no convierte ese fallo en otro evento ficticio. Si se cancela el futuro, el supervisor debe detener/reconciliar y gestionar el Gate pendiente. Sin persistencia durable nueva ni integración daemon/UI. No se toca Claude (PR #24) ni el Gate común.

## Validación diferida

```sh
cargo generate-lockfile
cargo fmt --all -- --check
cargo test --locked -p ai-provider-gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```
