# ADR-095: Copias revisadas de laboratorio y recuperación en frío

Los comandos reutilizan el snapshot consistente de SQLite y las leases
del almacenamiento. `lab-backup` devuelve versión de esquema, longitud
y SHA-256 de los bytes publicados. `lab-review-backup` vuelve a
verificar un snapshot local de confianza y sólo devuelve el recibo si la
copia es independiente y coherente. `lab-restore-reviewed` exige el
recibo exacto, comprueba los bytes antes de abrir SQLite y revalida el
origen antes de publicar. No sobrescribe el origen, otras bases ni
archivos existentes. El destino debe ser un directorio dedicado.

La copia restaurada pone en cuarentena el trabajo pendiente, revoca
permisos de reproducción y desactiva el autoarranque. El reinicio normal
usa la base existente; el proceso del daemon recupera ejecuciones no
terminales una sola vez. La prueba mata procesos reales y verifica que
se conservan el proyecto, la conversación, el mensaje, sus referencias y
la configuración efectiva después de abrir la base.

## Alcance

Sólo fixtures no sensibles. SHA-256 permite comparar con un recibo
conocido, pero no cifra, autentica ni otorga permisos. Los guardas
siguen rechazando datos reales de conversaciones, catálogos y CAS.
Siguen pendientes las copias utilizables de datos reales: cifrado y
gestión de claves, inventario coordinado de SQLite y CAS, y reconciliación
de supresiones con una autoridad vigente (ADR-042/043, D17/D243/D244).
No se reanuda la ejecución de un proveedor o un proceso externo.

## Reproducción

```sh
cargo test --locked -p ai-daemon --test crash_recovery
cargo test --locked -p ai-daemon --test smoke
```

Para fixtures en directorios privados, ejecutar
`lab-backup <datos> <copia>` y `lab-review-backup <copia>`; utilizar
el esquema, la longitud y el SHA-256 ya revisados en
`lab-restore-reviewed <copia> <destino-vacío> <schema> <bytes> <sha256>`.
No obtener el recibo de una copia de origen desconocido.
