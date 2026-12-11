# F03/F17 — journal de marcado de modelos (D28)

Registro privado gc/marks.json, JSON canónico acotado 4 MiB, revisión CAS, owner/library/coverage epoch, refs revision, marcas de blobs sin manifest ni pin, primera observación y gracia aprobada 24 h. Escritura staging en volumen destino, sync y publicación/replace; lector rechaza archivos inesperados, corrupción y cambios de identidad. Sin eliminación ni tarea automática. Mark reset al observar refs/pins, cobertura incompleta, cambio de epoch o tamaño. El host debe cambiar epoch ante pérdida de cobertura o referencias intermedias no observables; snapshots por sí solos no prueban continuidad. El hash no autentica registro ante escritor hostil ni evita rollback de archivo; autoridad durable de PR #1 y leases PR #10 pendientes. Un fichero perdido no autoriza borrado. Power-loss Windows no validado.

Dry-run de sweep para IDs explícitos, bloquea grace/pin/manifest/no marcado/no encontrado. Huella liga journal, inventario, refs, scope y ventana de review 5 min candidata. Revalidación rechaza cambio de inventario, referencias, revisión, reloj o bloqueadores; devuelve bytes posibles, no un permiso de unlink. No borrar manifests ni tags, no liberar espacio, no acceso por hash sin autorización. Inventario previo sigue informativo. Debe integrarse con barrier de runtime/refcounts/journal de efectos antes de habilitar borrado real.

Cinco pruebas escritas, no ejecutadas; simulan orphan tras crash, no operaciones de limpieza reales.
```sh
cargo test --locked -p ai-model-store --test gc_marks --test storage
```

## Consumidor offline de revisión de eliminación

model-store-probe reclaim-preview proyecta inventario/uso y bloqueadores para manifest/orphan explícitos, incluido historial de tags, referencias incompletas y manifests retenidos. No acepta cobertura/epoch/pins declarados por operador: fuerza complete=false, ningún byte elegible, no escribe marcas ni borra. Permite distinguir bloqueo local de falta de autoridad. Sigue pendiente barrier refs/leases y journal autoritativo PR #1/#10; sin compilación/validación manual.
