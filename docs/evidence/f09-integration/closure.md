# F09 — reconciliación con develop

Merge de develop e2052a9f875499f8a12420ed6884d6187954e432 en feature/f09-image-attachments, padre F09 7fb061ae7dc6fec846f4a2a692d35560b9d50eeb. Base común 3fb62ebbf241f3e8fe43a975ef37ebb1190c0dec. Árbol parte de develop y reaplica 60 archivos exclusivos F09 por blob exacto, 7 compartidos conciliados. lib.rs conserva cuerpo de develop e incorpora módulos F09; retrieval.rs conserva F09 (cambios de develop sobre base común sólo formato/trailing commas). PENDIENTE y VALIDATION conservan ambos historiales, CAPABILITIES actualiza filas F09, SHA256SUMS conserva inventario develop y reemplaza entradas F09. Sin modificar develop/main ni otras ramas.

## Gates reales

- Cargo.lock de develop conservado sin inventar resolución; faltan dependencias F09 y debe regenerarse con Cargo. No afirmar --locked válido.
- No hay cargo/rustc ni acceso git directo en el entorno de trabajo. Ninguna de las 109 pruebas F09 ha sido ejecutada.
- PR #1 sigue abierta; CAS/ACL autenticados todavía no disponibles como dependencia integrada. Sin copiar su código ni activar migraciones pendientes.
- Runtime visión/embeddings, sandbox PDF/OCR, handlers UI/daemon, receipts durables, permisos de transporte y validación física siguen abiertos.
- Las APIs F05/F08 de develop ahora están presentes en el árbol, no implica que el nuevo código se haya adaptado a todos sus cambios o probado.

```sh
cargo generate-lockfile
cargo test -p ai-context-engine --all-features
cargo test --workspace --locked
```

Revisar el diff de Cargo.lock y actualizar SHA256SUMS antes de ejecutar el gate completo scripts/validate.sh o scripts/validate.ps1. No release ni cierre de objetivos de producto sin evidencia.
