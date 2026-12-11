# ADR-055 — ResponseBlock F06b/F04d

Estado: laboratorio sobre PR #15, sin ejecución; numeración a reconciliar.

- Model JSON v1 tipado y acotado, host asigna scope/run/turn/workspace revision/block/revision y event ID. Dedup exacto, revision monotónica, rechazo sin raw ni sustitución del último bloque válido. Body hash version-local; no auth ni persistencia. No callback, CSS, JS, HTML activo, shell ni efecto. Fallback texto literal, renderer no debe interpretarlo como markup. Reusar Question Broker para request y respuestas, no nuevo motor de preguntas.
- Datos tipados: table text/integer/bool/unknown, sort/filter local, chart bar/line enteros y gaps, metric, checklist presentación. Provenance example/proposal/estimated/reported/measured; evidencia host exacta al body hash, scope/revision/timestamp, no verificación semántica automática.
- DiagramSpec nodes/edges/groups/direction, 200/500 caps. Preview sencillo determinista DAG longest path o cyclic grid; no motor general ni renderer ni semántica de sequence/ER. Evaluación de Graphviz/D2/Rust layout y selección F00a, layout avanzado, fuente/rangos y SVG/PNG quedan pendientes. No ejecución ni import de SVG.
- 18 pruebas Rust escritas no ejecutadas. Sin deps/migraciones. Integrar UI #3, F01c journal, F06a, F04c, F06c, F25e y evaluar límites/calidad. No marcar fases cerradas.

Incremento F06b/F04d: Frame host-owned recibe UTF-8 fragmentado por secuencia, límite 64 KiB/1024 chunks y TTL, sólo publica al completar; poison/cancel/timeout conserva bloque anterior y fallback constante. Orden de creación estable, pregunta activa sólo antes de expiración. SourceRef revisada por host liga bloque/body/node/root/path/rango/hash/evidencia, reutiliza validación de read y devuelve Current/Stale/Unknown sólo con permiso externo y observación exacta; no abre archivo. SVG generado con elementos fijos, texto XML escapado, sin scripts/links/recursos externos, tamaño de salida y viewport acotados, provenance visible y descripción textual; preview simple sin layout general, routing avanzado, rasterización o renderer. Seis pruebas adicionales escritas, no ejecutadas; host debe verificar fuente/evidencia, permisos, reloj, stream y renderer. Sin nuevas dependencias.


Incremento F06b/c 2026-12-11: Code/FileChanges declarativos, payload literal de copia y edición del broker, Conversation por run/turn con rechazo de frames tardíos y entrega única de Response al host. Archive v1 exporta y decodifica histórico acotado y de sólo lectura, ligado a scope/run y digest externo; excluye valores de formularios y autoridad de broker; provenance histórica no revalidada. No persistencia SQLite, auth, UI, IPC ni transporte real. Ocho pruebas nuevas acumuladas en estos tres incrementos, no ejecutadas; sin dependencias ni migraciones. Límites provisionales y política de almacenamiento/retención pendientes.


F06b/c tool lifecycle: requested, awaiting approval, authorized running, observed success, failed, cancelled. Cards derived from actual Harness transitions, stable call/turn and request revision, monotonic timestamps, evidence and reconciliation flag; no raw arguments or outputs. Authorized running is not proof of OS execution. Two new contract tests written, not executed. Native display and real executors remain pending. SQLite archive schema must be allocated in the coordinated migration stream with backup inventory and tombstone deletion; no conflicting migration number introduced in PR #15.


F06b/c consumer integration: conversation-bound single in-flight frames with turn/revision checks, bounded presentation pages including tool-only turns, historical form status without draft values, scoped table/chart/diagram operations, explicit clipboard host port and form cancellation. Three tests written, not executed. This is the consumer core, not a native toolkit, OS clipboard, IPC endpoint or provider transport. No dependencies or migrations.


F06c answer delivery: one-shot in-process AnswerTransport port, original host route scope/run/provider binding/policy/TTL preflight, typed user-answer packet, broker resume exactly once, receipt accepted/not sent/unknown, no automatic retry, ambiguous outcome requires reconciliation and cancels local run. Three regression tests written, not executed. Adapter must establish original provider request binding and revalidate live account immediately before effect. Actual Codex/Claude/local model adapter, durable delivery journal, authorization, IPC and end-to-end verification remain open. No new dependencies or migrations.


F06c delivery hardening: pin original reviewed route before any answer, immutable for question incarnation, reject account/session substitution even if caller and transport agree on a different route, no direct conversation resume for a bound question, redacted receipt by turn, reject reuse of previous acknowledgement evidence. One additional test and existing delivery regression expanded; not executed. Real provider adapter and durable receipts still pending.


F06b/c client protocol v1: authenticated-host-bound session, strict versioned JSON with bounded request/reply, exact block fingerprint/revision/question incarnation, list/get/copy/check/form/table/chart/diagram operations and historical privacy. Two tests written, not executed. See docs/evidence/f06b-response-blocks/client-protocol.md. Product IPC endpoint and renderer remain pending; diagnostic endpoint unchanged.


F06b archive SQLite adapter and feature migration candidate: exact UID/owner/run-session/chat/workspace/project binding, CAS generation, SHA-256 envelope validation, tombstone trigger and integrity query. Pending migration is not registered, Instance APIs fail closed until coordinator registers it. Backup inventory and full upgrade/restore tests require PR #1 coordination. No dependencies or numbered migration added. See docs/evidence/f06b-response-blocks/sqlite-handoff.md.
