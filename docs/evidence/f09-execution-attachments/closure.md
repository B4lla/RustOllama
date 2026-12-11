# F09 — resultados de terminal y Git

Feature execution-attachments-lab conecta tipos reales ai-terminal::ExecResult y ai-tool-broker::Request, no ejecuta procesos. Scope exacto, fingerprint Execute, run host, reaping del hijo directo, un stream explícito, límite conjunto, UTF-8 estricto, rechazo de controles y de IoFailure. Cancel/timeout/output limit son parciales, no resultado completo; exit sin código diferenciado. El host debe verificar asociación run/request/result, clasificación y aprobación; ExecResult no es un recibo autenticado. No normalización ANSI ni inclusión automática de argv/env/otro stream.

Git: ai-git-inspect::parse_changes sobre captura name-status -z, identidad old/new por tipo de cambio, una coincidencia, revisión y hashes exactos; valida coordenadas y recuento de líneas de cada hunk suministrado antes de usar diff_context. Subconjunto conservador de diff textual por archivo (sin headers, binarios, conflictos, cambios sólo de modo o combined diff); no genera ni invoca Git, no sustituye parser F08 de captura completa. Host debe acreditar que cambios, hunks y snapshots son de la misma captura. Cada original tiene namespace/hash/provenance específicos. Derivados LocalOnly, revisión explícita de fragmentos por host, journal/lease y attach al Ledger. Revocación posterior requiere detach y limpieza coordinada; no red ni CAS.

Cuatro pruebas escritas, no ejecutadas; fixtures tipados y SQL real en test. Pendientes wiring de terminal/daemon y UI, captura Git completa F08, ACL autenticada, CAS y validación.

```sh
cargo test -p ai-context-engine --features execution-attachments-lab --test execution_attachments
cargo test -p ai-context-engine --all-features
```
