# ADR-008 — Ledger de contexto aislado

Estado: provisional, sólo laboratorio; F07 depende de F06 todavía abierta.

## Decisión

Reutilizar `ai-domain::Observation` para separar desconocido, estimado, medido y reportado, y los IDs de ámbitos. `ai-context-engine` mantiene metadatos inmutables y una proyección ordenada de IDs activos. SHA-256 con dominio y longitudes delimita la identidad del snapshot por ámbito, modelo, tokenizer, plantilla/toolset, presupuesto y revisión. Una receipt de host indica el hash del prompt serializado y recuento; no se confía en la suma de items como total. No se almacena prompt, no hay estimador ficticio.

Preview sólo sustituye bloque contiguo de History no fijado ni crítico, con referencias exactas y evidencia de revisión suministrada por el host. Las demás categorías, incluidos pares tool call/result, quedan intactas. Prohibir resumen recursivo y reclasificación de LocalOnly a ExportAuthorized. La operación sólo modifica contexto activo; no reescribe metadata original, no modifica permisos. Commit requiere estado idle y receipts medidos para los dos snapshots, reducción mínima y presupuesto suficiente. Undo de una revisión, con recuento nuevo y sólo si cabe, nunca reautoriza herramientas. Append y rebind invalidan undo y recuento.

La política local valida umbral absoluto/porcentual, reserva, cooldown, no repetir la última revisión y máximo de intentos por instancia de Gate. Native/external no ejecutan nada; no simular integración. La reserva de intento es en memoria; el futuro host debe serializar y persistir antes de efectos. Política y ledger son contratos separados, no un scheduler de compacción.

## Alternativas y límites

No introducir tokenizer inventado, estimación por caracteres, LLM de resumen, base de datos paralela ni llamadas upstream hasta tener F06 y bindings reales. No se elige representación final de historial ni defaults de producto. Los límites de metadatos y reglas de selección se han elegido para el laboratorio, no como requisitos de usuario. Los hashes no prueban autenticidad; la clasificación, receipt, actividad y evidencia deben provenir de un host autenticado. No hay prueba semántica de retención, almacenamiento durable, verificación de contenido, autorización de egress, validez de approvals, reloj monotónico real ni recuperación tras crash. No hay caché de tokens ni benchmark. Ver D54–D60.

## Gate

Compilar y ejecutar tests, cerrar F06/F06a, validar tokenizer/template con un runtime real y contrastar conteos, probar retención de requisitos y revisiones en tareas antes/después, integrar journal/lease y revisar seguridad antes de conectar el producto. F07/F07a/F07b permanecen abiertas.

F07a integración: summary preview/commit reutiliza Ledger, exige fuentes History contiguas elegibles y sin dependencias de retenidos, preserva confidencialidad, unifica undo y permite ExpandSummary posterior si caben originales y no rompe dependencias; rechaza duplicar originales junto a su resumen. AssemblyReview liga además hash de prompt serializado, count medido/evidence y ventana de validez. D57 R2: Percent sobre entrada efectiva (window - output reserve - margin), no ventana bruta; test anterior actualizado. Cinco pruebas adicionales escritas, no ejecutadas; sin generación o verificación semántica de resúmenes ni integración de proveedores.
