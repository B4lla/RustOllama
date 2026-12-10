# F01: primer arranque y migraciones

`ai-daemon serve <directorio-de-datos>` crea el almacén cuando el
directorio privado ya existe y no contiene la base ni archivos SQLite
asociados. Aplica en una transacción todas las migraciones a un SQLite
temporal, comprueba la integridad y sólo entonces publica
`state.sqlite3`, sin reemplazar archivos. La misma exclusión cubre
detección, publicación y apertura. No crea el directorio, no abre IPC
ni activa el autoarranque por sí solo.

La ruta de arranque abre una base actual al volver a ejecutarse.
Una base existente antigua, más nueva o dañada nunca se sobrescribe
ni se actualiza al arrancar. Para una versión anterior soportada,
con el daemon detenido, una copia offline verificada y autorización
del operador, se usa `upgrade`. El comando aplica las migraciones
pendientes en una transacción y publica la versión real. Ante error
de migración no confirma el DDL parcial. Los diagnósticos `status` y
`check` no inicializan la base.

Prueba descartable en Linux:

```sh
lab=$(mktemp -d)
cargo run --locked -p ai-daemon -- bootstrap "$lab"
cargo run --locked -p ai-daemon -- bootstrap "$lab"
cargo run --locked -p ai-daemon -- check "$lab"
```

La primera llamada imprime `storage=created`, la segunda
`storage=opened`. En Windows entrega como argumento un directorio ya
privado por ACL. El laboratorio no verifica ACL de Windows ni protege
contra modificaciones hostiles del mismo usuario. No usarlo para probar
migraciones sobre el único ejemplar de una base real.

```sh
cargo test --locked -p ai-persistence --test bootstrap --test migration_atomicity
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
```
