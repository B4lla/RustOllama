# ADR-063 — Ledger y retrieval v19/v20 offline
Estado: código escrito, sin ejecución. Sin migración, dependencia ni efecto de producto.

- Items y lineage de summary se registran atómicamente contra CAS existente. Fuente history no crítica y confidencialidad no degradada según v19. Labels no conceden exportación. No se genera texto.
- Revisión con cabeza exacta, orden, pin, tokens unknown/estimated/measured y recibo en una transacción. Compact/undo opcional se inserta en la misma transacción; triggers exigen observaciones measured declaradas, identidad de modelo/tokenizer/tools, presupuesto, preservación de miembros protegidos y undo de orden exacto. API exige además mismo presupuesto antes/después. No prueba medición ni autoriza compactación. Revisión ordinaria no es política de retención.
- Adjuntos y derivados referencian CAS exacto. Fuente/rangos/sello atómicos por revisión previa. Rango no solapado, dentro de tamaño, líneas ordenadas; no se verifica contenido físico, UTF-8 ni hash de workspace real.
- Revocación lógica retira de vista current inmediatamente, no borra historia/CAS ni caché externa. Listado sólo latest sellado/no revocado de workspace hash aportado; cada página de rangos revalida fuente exacta y scope en la misma transacción. No fallback a histórico.
- Límites defensivos 128 fuentes, 512 miembros, 1024 chunks y 64 por página. UID suministrado por host no autentica aplicación. No FTS/embeddings, extracción, tokenización, permiso, lease runtime, compaction efectiva o reconciliación.

Gates F00/F01/F07/F09 siguen abiertos. A1–A5 intactas.
