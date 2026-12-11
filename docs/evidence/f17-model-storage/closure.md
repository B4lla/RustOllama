# F03/F17 — inventario de almacenamiento y preview de limpieza

Inventory usa Store existente y su lock cooperativo. Contabiliza blobs únicos, manifiestos, tags, staging, partials físicos y reserva lógica; espacio libre de filesystem. Inventario acotado 32768 entradas, cancelación, verifica integridad de manifiestos/refs/tamaños y rechaza enlaces/objetos inesperados. No confundir longitud lógica con bloques físicos. Audit explícito rehash una vez cada blob, cancelación y progreso; no ejecuta modelo ni repara.

Preview exige selección explícita de manifiestos/orphans y snapshot host owner/revision/coverage de pins y leases. Conserva blobs compartidos, tags y refs; cobertura incompleta bloquea. Candidatos de orphan sólo si no hay manifest y elección explícita. Huella de inventario y refs, sólo informativa, sin autorización ni borrado; no implementa lease manager ni prueba cobertura real. No modifica tags, blobs o manifests. No GC destructivo hasta integrar gate runtime, journal durable y refcounts PR #1/#10; no liberar espacio por preview. El inventario no verifica ACL ni rutas bajo escritor hostil.

Tres pruebas escritas, no ejecutadas.
```sh
cargo generate-lockfile
cargo test --locked -p ai-model-store --test storage
cargo test --locked -p ai-model-store --test download
```

## Preparación de traslado de biblioteca

`Store::preview_relocation` y `Review::apply` copian una biblioteca privada quiescente a destino existente vacío o subconjunto exacto, con ambos locks, identidad de biblioteca conservada, inventario/raíces/TTL y cuota explícitos. Publica blobs/manifests/tags por orden con hash, fsync y no-clobber; verifica contenido de archivos ya presentes, conserva originales e historial. Rechaza staging/descargas no vacíos, GC, rutas solapadas y objetos desconocidos. Fallo deja copia parcial inerte para nueva revisión; no cambia binding ni prueba ausencia de consumidores externos. CLI copy-library exige aprobación interactiva. Sin compilación/validación manual.
