# ADR-035 — Historial local de conversaciones (F01-R7)

Estado: implementación parcial de laboratorio, evidencia independiente SQLite; compilación pendiente.

## Decisión

Continuar el storage SQLite canónico, no crear un almacén paralelo. Migración explícita 6, tablas `conversation` y `conversation_message` por owner; la consulta deriva owner del binding UID local. La CLI Linux usa la UID obtenida por el mecanismo OS existente y el lease offline. No habilita IPC de mensajes, proveedores, acciones de modelo ni datos sensibles. Roles `user`/`assistant` son etiquetas de fixture, nunca autoridad ni prueba de procedencia. No hay TTL de historial. Orden por secuencia transaccional, IDs de mensaje únicos por chat, duplicados rechazados sin reemplazar contenido; timestamps no decrecientes. Los identificadores textuales siguen siendo provisionales; UUID v7 requiere su gate.

Página inicial de laboratorio: 16 mensajes de hasta 64 KiB UTF-8 cada uno, sin truncamiento ni carga de todo el historial. Conversaciones paginadas por ID, mensajes por secuencia. Entrada por stdin explícito y salida con escapes de caracteres de control; no registrar texto en errores. No implica límite de tokens de producto. Borrado completo del chat confirmado explícitamente, una única sentencia con trigger elimina filas de mensajes y conserva identidad/tombstone; no permite recrear ese ID dentro de la misma DB. No se afirma borrado físico, trazabilidad criptográfica o reconciliación con CAS/jobs/backup. Integridad comprueba gaps internos y timestamps; no certifica que no falten mensajes al final ni autenticidad.

El backup/restore de laboratorio sin cifrar se bloquea para DB v6 con cualquier fila de conversación (incluidas eliminadas), y se vuelve a verificar la copia temporal antes de publicación. Continúan permitidas las copias de fixtures sin historial. Operaciones sólo en DB/snapshot confiables sin escritores no cooperativos. No hay cifrado, exclusión de secretos ni registro de tombstones externo, y una copia antigua anterior a la creación del chat no conserva su identidad retirada. No usar copias manuales ni datos reales. A4 permanece abierta. El guard no es un control de exfiltración frente al usuario local ni un sustituto de ACL.

## Pendiente

D229–D230: scopes workspace/proyecto/sesión, vínculos run/job y retención coordinada, IDs UUIDv7 y tokens reales, streams/attachments CAS y búsqueda, permisos por aplicación, Windows SID/ACL, cuotas, restauración cifrada con reconciliación de tombstones, redacción y evaluación. Validar SQLx/CLI, rendimiento, crash/power loss, entradas Unicode y terminal, límites y comportamiento multiusuario. F01b/F01c de producto siguen sujetas a sus gates. Sin permisos externos ni cambios de producto aprobados.
