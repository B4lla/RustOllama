# ADR-082 — Revisión temporal y payload de scheduler

Estado: implementación offline escrita, aceptación pendiente.

Se reutiliza v16 sin DDL. Review de job/revisión viva exacta y horizonte finito (máx 128), enum temporal separado del estado durable, reloj UTC declarado no anterior a mutaciones del job. Due inclusivo, latest_start inclusivo, expiry exclusivo. One-shot vencido muestra missed manual; recurring Skip propone omitir; RunOnce conserva sólo la última ocurrencia due, incluso si es terminal (no revive anteriores); latest vencida antes de expiry se muestra CatchUpReview y no se admite fuera de la ventana v16. Intentos agotados o retry fuera de ventana requieren revisión/expiry. No política de gracia inventada. Próximo wakeup futuro es hint, no timer. Pausa nunca es autorización.

Digest interno v1 domain-separated y length-prefix sobre owner/scope/job/revision/time, config, artifacts, ocurrencias, intentos y leases. Cierre explícito sólo de Skip/Superseded/Expired pending en una transacción con digest y now exactos; sin liberar recursos, saltar activos o ejecutar catch-up. Replay del digest anterior tras mutación falla cerrado. No watermark durable si no hay mutación; monotonic/auth y cierre de scopes históricos pendientes.

Preflight local de draft pausado, digest exacto, prompt físico UTF-8 no vacío y sin NUL (máx 64 KiB), snapshot opcional CAS bajo límite explícito hasta inline cap, recheck de scope/current workspace y metadata. En scopes no global se exige workspace actual explícito; no se interpreta snapshot como manifest ni se vincula semánticamente al workspace, no se autoriza acceso, no se devuelve texto. Provider queda fuera del preflight, sin gasto. F16 arming/dispatch, RRULE/TZDB, grants, timers, ejecución, leases y UI siguen abiertos. A1–A5 intactas.
