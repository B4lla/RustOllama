# F03/F17 — admisión por volumen (D28/D30)

Policy configurable max_store_bytes/min_free_bytes/inventory_limit. Assessment puro suma blobs únicos, manifests, tags, staging, partials físicos (longitud lógica) y journal GC/lock conocidos, reservas pendientes sin doble conteo, nueva reserva, copia completa de staging y margen candidato de metadata 256 KiB. Compara pico lógico de store con límite y espacio libre real del filesystem con margen OS. Rechaza incoherencia/overflow. No es cuota de bloques físicos, ni medición global de todos los archivos del volumen, ni aislamiento multi-tenant. El host debe suministrar identidad/política del volumen y coordinar otros stores/escritores; no garantiza disponibilidad futura, ACL o bloqueo OS frente a terceros.

Session::open_with_quota valida antes de crear checkpoint, reconoce reanudación existente sin duplicar reserva, vuelve a comprobar al append e install; import_with_quota antes de staging limita copia a tamaño admitido. Reserva lógica no preasigna espacio. Rutas anteriores siguen lab y no son gates de producto; Settings/daemon deben usar las vías con quota exclusivamente. Sin migración, sin borrado ni cambios de runtime. Política no se persiste todavía, falta asignación por volumen, contabilización física y shared reservations de PR #1/#10.

Seis pruebas Rust nuevas escritas, no ejecutadas; incluye aritmética, rechazo de import y download, reanudación y presión de staging. 
```sh
cargo test --locked -p ai-model-store --test volume_quota --test download --test gc_marks --test storage
```
