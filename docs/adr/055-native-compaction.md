# ADR-055 — Native compaction F07b/F13a/F14a

Estado: laboratorio sobre PR #11, no ejecución. Numeración a reconciliar.

- Reusar Binding, ThreadBinding y lifecycle Pool, claim por lease exacto y bloqueo de clean finish genérico mientras mantenimiento activo. No nuevo scheduler, vault o adapter. Host serializa turns, config y compaction y verifica capability real por release/surface/native session/policy. A2: subscription autorizada únicamente; lifecycle no admite Claude SDK. Sin vendor RPC, CLI slash o historial privado.
- Precedence exact account/model + workspace/project/chat, default externo; umbral absoluto/percent sobre configured effective input menos output/tools. Unknown/estimated no auto; occupancy distinta de acumulado/cache/reasoning. Applied threshold vs window, native owner no host auto, HostBeforeTurn requiere Disabled observado, manual support y occupancy Reported. Config Immediate sólo; deferred no restart.
- Exact review, timeout, ack distinto de terminal, positive idle/effects y worker observation. No reduction/missing usage/applied mismatch/failure bloquea hasta revisión; bounded history, cooldown, attempts y revision/action idempotence; unknown quarantine y reconciliación retired lifecycle, no late success/replay/undo. No contenido privado ni export.
- 13 pruebas nuevas escritas no ejecutadas, sin deps/migraciones. Integrar F07a/F01c/F12/F13/F14/F10b, official schema/adapter, dispatcher, journal, UI y evals. Límites provisionales; no certificar compatibilidad.
