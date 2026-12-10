# ADR-071 — Identidad exacta de revisión para recuperación y review

Estado: implementación offline escrita, aceptación pendiente. F04b/F09/F05.

El hash de contenido no identifica una revisión ni una época. Se añade WorkspaceSnapshot con workspace_id, WorkspaceHead (ID/epoch/seq) y manifest_hash, obtenido mediante resolución de scope vivo. La migración aditiva v28 asocia cada fuente indexada a una revisión exacta de workspace con FK, guarda de nacimiento, inmutabilidad y vista vigente; la inserción del vínculo ocurre con fuente, chunks y seal en una sola transacción. Sólo la última revisión de fuente, attachment no revocado, scope vivo y workspace actual se exponen por la vista. Un cambio de ID invalida incluso con bytes iguales. La API index_attachment_text requiere ahora el snapshot observado, no sólo digest. Los consumidores metadata-only existentes conservan contratos y no acreditan contenido. Para fuentes legacy, crear nueva revisión con indexado físico explícito; no fabricar vínculo retroactivo.

La lectura de chunk físico exige pertenencia a la vista vinculada, valida hash/bytes/line ranges y revalida attachment. read_cas_bytes rechaza namespace attachment; sólo el consumidor de adjuntos puede utilizar la lectura interna con identidad y revocación verificadas. No se elimina contenido físico, no se revocan bytes exportados, copias independientes ni aliases en otros namespaces; el host sigue siendo confiable y la auditoría física no es un grant.

El hash de política efectiva cambia de dominio v1 a v2 e incorpora workspace ID, revision ID, epoch, seq y manifest digest. El campo público workspace_revision conserva el digest anterior; hashes v1 no se reutilizan, incluso sin workspace. No se reescribe el historial de approvals ni se habilita dispatch. Reevaluación de reviews antiguos falla cerrado según estado/política actual.

Pendiente: grants autenticados, integración con contexto real y lineage de adjuntos, indexado persistente/FTS/embeddings, revocación de caché, extractor/MIME real, tokenizer, carreras y filesystem adversarial, UI/IPC, retención/GC y backup cifrado. El snapshot es identidad lógica, no prueba de archivos físicos ni autorización.
