# ADR-094: Inventario local de modelos y referencias a archivos

La API de persistencia expone tres inventarios paginados, reutilizando
los guardados existentes de GGUF, adjuntos y manifiestos de workspace.
No se añaden tablas, migraciones, dependencias, descargas ni escaneos
del disco.

- Modelos: revisiones con un vínculo persistente exacto a pesos y
  manifiesto. Se pagina por ID y número de revisión; un manifiesto
  antiguo sin pesos vinculados no se anuncia como instalado. Esta lista
  describe lo registrado, no garantiza que los bytes sigan intactos;
  antes de usarlos se mantiene la verificación física por hash.
- Adjuntos: referencia y metadatos en el ámbito exacto (workspace,
  proyecto o sesión). No mezcla ámbitos, deja visible la revocación como
  dato histórico y no lee ni expone el contenido. Un adjunto revocado
  sigue sin poder abrirse.
- Archivos de proyecto: referencias del manifiesto guardado, acotadas a
  un proyecto y una revisión exacta. Cada página vuelve a comprobar
  propietario, identidad y política de la raíz vigente, versión y hash
  del manifiesto. Si cambia la raíz, el cursor no permite continuar con
  la anterior. Las rutas son lógicas, no accesos al sistema de archivos.

Las dos vistas de diagnóstico del daemon en Linux, sobre un directorio ya
poblado, omiten rutas físicas, hashes y referencias internas:

```sh
cargo build --locked -p ai-daemon
./target/debug/ai-daemon lab-list-installed-models <directorio-privado>
./target/debug/ai-daemon lab-list-attachment-refs <directorio-privado> project <id-proyecto>
```

La vista de archivos de workspace es una API interna que exige la
referencia exacta y la raíz que ya usa el almacén; no se añade un comando
que acepte rutas arbitrarias. Para reproducir con datos sintéticos:

```sh
cargo test --locked -p ai-persistence --test integrated_models --test integrated_attachments --test sync_test_jobs
cargo test --locked -p ai-daemon --test smoke offline_inventory_recovers_models_and_attachment_metadata
```
