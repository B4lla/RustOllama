# ADR-060 — Recuperación scheduler y preguntas durables
Estado: código offline escrito, sin ejecución; esquema 26 sin cambios.

## Scheduler
- Historial de una ocurrencia, exacto por scope vivo, máximo 3 intentos; valida secuencia, identidades, timestamps y release. Una referencia no es credencial.
- Recovery bajo lease exclusiva de Instance antes de admisión, explícito por scope. Observación UTC suministrada por host, rechaza retroceso respecto a intento activo. Pasa reserved/running/cancel_requested con lease vencida a unknown, conserva slot y nunca declara resultado físico. Expira pendientes sólo por expiry absoluta; no infiere missed policy, no libera intentos ni despacha. Un batch comparte límite 128 y devuelve indicador de pendientes de sweep.
- No se ejecuta en startup automáticamente: productor, identidad, fencing efectivo, reloj y reconciliación física no disponibles.

## Question Broker
- Alta de pregunta y blockers atómica, exacta por UID/session y FK de run/CAS. No se asigna ni bloquea una tarea real sólo por insertar labels.
- Respuesta compara última versión, añade referencia CAS con trigger v17 de finalización. Replay con mismo key/question/session/version/ref/hash/complete devuelve recibo original; key alterada rechazada. Timestamp de retry no sustituye al original. No se reanuda el run.
- Cancelación requiere versión exacta; expiry explícita por sesión y UTC. Lectura redactada con keyset, sin payloads, hashes, grants o secretos. Límites defensivos: 128 blockers y versiones nuevas, 64 por página, 128 por sweep. Scope cerrado no habilita lectura por esta API.
- Host debe validar payload, autorización, versión de workspace y autenticidad antes de uso real. No se infiere consentimiento de una respuesta. No se añade transición de reanudación hasta existir productor y evidencia efectiva.

Gates: F00/F01/F06/F15/F16 abiertos. Pruebas escritas no ejecutadas; sin dependencias, migraciones o efectos de producto. A1–A5 intactas.
