# F09 — incorporación y retirada del contexto local

Resultados de terminal host-fed: selección explícita de stdout/stderr UTF-8, captura máxima de 1 MiB, digest exacto, estado de finalización y truncación ligados a provenance, sin ejecución ni inclusión automática del comando/entorno. Rechaza controles no textuales; no normaliza ANSI ni afirma que datos confidenciales estén detectados. El adaptador de terminal real debe entregar una captura revisada y aplicar ACL.

Batches atómicos de derivados locales (texto, PDF/OCR/caption y terminal) en Ledger: scope, revisión de workspace, fingerprint de contexto, lease vigente, autorización final del host, capacidad y duplicados. Revocación previa en Registry y retirada exacta de metadatos de contexto por receipt, invalidando conteo/undo; retry idempotente y sin mutar ante identidad/revisión incorrectas. No persiste receipts ni coordina con CAS/FTS; el host debe retener todos los receipts y mantener un fence durante el efecto. No representa borrado físico ni revocación remota. No se exportan datos.

## Validación diferida

```sh
cargo test -p ai-context-engine --test attachment_context
cargo test -p ai-context-engine --all-features
```

Tres pruebas nuevas escritas, no ejecutadas; falta integración del terminal real, UI, daemon, journal y CAS/ACL autenticados.
