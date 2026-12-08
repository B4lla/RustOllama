# ADR-062 — Autoridad y auditoría offline v18

Estado: código escrito, sin ejecución. Sin migración, dependencia ni efecto de producto.

- Política: append condicionado por versión exacta; reglas y sello en una transacción. Lectura exacta o última, nunca fallback silencioso si última no sellada. Hash aportado por host no demuestra canonicalización; allow declarativo no concede permiso, reglas vacías no implican acceso. Límite defensivo 128 reglas; páginas 64.
- Intent: identidad/idempotency key inmutables y replay exacto de todos los campos, incluido contexto workspace/cuenta, hashes y timestamps. Scope vivo exacto UID/session y run ligado por FK/trigger. No se resuelve herramienta.
- Decisión: exige revisión exacta y run no terminal; actor_ref declarado no autenticado. Una decisión por intent, TTL v18. Denial inserta evento terminal atómicamente. Approved queda pending. No API de consumo/dispatch ni tokens. Retirada sólo de pending, conserva decisión e impide dispatch según FSM v18.
- Recovery: operación explícita offline bajo lease antes de admisión, scope vivo y UTC aportado. Pasa dispatch existente a unknown sin resolver ni repetir; cierra pending por deadline/expiry con cancelación metadata. Batch compartido 128. No revoca grants ni cancela procesos físicos.
- Auditoría: páginas de intents y máximo tres eventos de v18, secuencia y transiciones verificadas; no args, actor, hashes/evidence payload en proyección de auditoría. No prueba integridad criptográfica o autenticidad.

Gates F00/F01/F05/F06 abiertos: auth real, canonicalización/evaluación, revalidación de políticas, workspace, schema/args, cuenta, reloj, grant/revocación, aprobación consumible ligada a dispatch, sandbox y reconciliación física. Scopes cerrados requieren protocolo independiente. A1–A5 intactas.
