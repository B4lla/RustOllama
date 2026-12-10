# ADR-099: Restauración aislada de fixtures cifrados

**Estado:** laboratorio. No habilita restauración con datos reales.

`restore_sealed_fixture_file` recibe un archivo sellado, el recibo exacto
revisado de su SQLite y la clave de laboratorio. Mantiene ambos leases locales.
Primero examina el destino: debe ser un directorio privado, distinto y sin
entradas aparte del lease. Nunca reemplaza una base. Autentica el sobre y
comprueba esquema, longitud y SHA-256 antes de escribir plaintext; rechaza
sobres que contengan blobs de CAS en este camino.

Solo tras esa comprobación escribe el SQLite en un directorio temporal
privado dentro del destino. Vuelve a verificar integridad y aplica el
mismo guarda que rechaza historial y otros datos fuera del fixture. Un sobre
autenticado no dispensa ese guarda. Usa la misma transacción de cuarentena
que la restauración de fixtures sin cifrar: desactiva autoarranque, revoca
permisos de reproducción, interrumpe ejecuciones incompletas y cancela o
marca desconocido el mantenimiento pendiente. No reejecuta ninguna tarea.

Antes de publicar confirma que SQLite ha cerrado, que no quedaron archivos
compañeros en el área temporal y que el ciphertext sigue siendo el mismo.
Sincroniza el archivo y publica mediante creación sin sobrescritura, con
sincronización adicional del directorio en Linux. Una publicación con
durabilidad incierta no se comunica como revertida. Una clave, recibo o
payload inválidos dejan el destino sin una base publicada. El área privada
solo puede contener plaintext de fixtures y no pretende borrado seguro ni
limpieza tras caída abrupta. No modifica ni extrae junto al origen.

Siguen abiertos el vault, la restauración de objetos reales de CAS, la
reconciliación autenticada de supresiones, la publicación operativa y la
recuperación verificada tras pérdida eléctrica.

```sh
cargo test --locked -p ai-persistence --test backup_envelope
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
```
