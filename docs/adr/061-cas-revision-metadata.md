# ADR-061 — Consumidores Rust de CAS y revisiones v14/v15

Estado: código offline escrito, no ejecutado. Esquema 26 intacto.

- CAS: registro atómico de metadata de blob y ref por ámbito vivo; dedup únicamente con tamaño coincidente y commit anterior o igual a la observación aportada. Hash no prueba bytes. ID existente/tombstone no se reemplaza. No inventario de blobs global por API.
- Pin con hash y valor anterior; leases de metadata con ID no reutilizable y release explícita por referencia/hash/adquisición. La caducidad no libera una lease ni acredita cese. Tombstone sólo lógico, sujeto a pin, lease y FK de consumidores. No unlink, descarga ni GC.
- Revisiones: append de modelo por versión anterior exacta; tags con versiones y retiro inmutable. Workspace append exige cabeza completa; primera época 1, nueva época explícita con cabeza existente, sin cambiar archivos. Manifest debe referirse a CAS del namespace y ámbito correctos.
- Lecturas paginadas acotadas (64) e identidades/estados verificados. UID aportado por host confiable no autentica aplicación. Los scopes no vivos no tienen acceso por estas APIs.
- No se modifica la cadena DDL ni se crean efectos externos. Host deberá verificar blob físico, identidad, permisos, quiescencia, rutas y coherencia de snapshots; faltan restore cifrado, GC, quotas, reconciliación, import/export, integración runtime/editor/sync.

F00/F01/F03/F04/F19 permanecen abiertas. Pruebas escritas no ejecutadas. A1–A5 intactas.

Los fixtures de integración de v16 y v17 usan la nueva API de registro CAS en lugar de INSERT directo. Se comprueba retención FK de prompt, spec y respuesta. Los fixtures de intentos activos siguen usando SQL explícito porque dispatch no está habilitado.
