# ADR-061 — Metadatos normalizados del scheduler lab

Estado: escrito, no compilado ni ejecutado. SQLite lab v3, no wire v3 ni producto F01/v12.

- Tablas separadas calendario, linaje, control sin mapa grants, grant por ID y política compartida; JSON exacto con columnas generadas tipadas, FKs, guards de identidad/cursor/revocación/budget, no delete. Campos numéricos generados limitados a i64; fuera de rango falla transacción. Checkpoint sigue autoridad; verificación bilateral de proyección y último evento.
- Eventos de cambio por entidad y generación, no duplicar noop. Detalle de operación específico separado de categoría histórica; operaciones previas sin detalle. CAS conserva toda la proyección y eventos en una transacción. No autentica la evidencia.
- Instalación nueva v3, upgrade v1 explícito conserva baseline v2 y crea metadata, upgrade_v2 explícito verifica primero v2 y scope, baseline de metadata en generación actual; no se inventa historia. Open exige v3. Wire v1–v4 intacto. Schema allowlist ampliada.
- Lecturas paginadas scope exacto por entidad y detalle, sin secretos ni permisos implícitos. No retención, poda, cuotas de journal, migración TZDB, autenticidad/cifrado, DB producto ni integración daemon. 5 Rust y 3 SQL escritas no ejecutadas.
