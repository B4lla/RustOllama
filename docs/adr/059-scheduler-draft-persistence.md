# ADR-059 — Autoría persistente de borradores scheduler

Estado: código escrito, no ejecutado. Sobre la cadena v1–26 de PR #1.

- Alta atómica de job pausado, revisión inmutable y ocurrencias finitas. Referencias CAS verificadas por FK; sin verificación física. El host suministra UID local y timestamps UTC; la identidad de app y autorización siguen fuera de este módulo.
- Revisar sólo con versión exacta, job pausado y todas las ocurrencias anteriores terminales. Las claves de idempotencia y due UTC no se reutilizan. Se permite cancelar sólo pendientes; pausa no equivale a cancelación física. Retiro conserva tombstone.
- Paginación exclusiva por job ID o due UTC, límites 64, sin prompt/hash/cuenta/grants en salida. Una transacción comprueba binding y ámbito vivo antes de lectura o escritura.
- Límites de 128 ocurrencias y max_attempts v16 son defensivos. RRULE y TZID son metadata sin validación calendárica, sin extensión automática de horizonte.
- No hay arming, reserva, dispatch, resolución de intentos, acceso externo ni migración. No se confunde referencia con permiso. F16 sigue abierta por las dependencias del plan.

Las cuatro pruebas Rust están escritas; requieren toolchain y lockfile resueltos. No se declara aceptación.
