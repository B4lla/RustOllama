# ADR-100: Generaciones de claves separadas de las copias

**Estado:** contrato del vault y flujo rotativo de laboratorio. No se conecta a
un almacén nativo y no habilita copias o restauraciones de datos reales.

El formato v2 amplía la cabecera externa con un selector formado por generación
monótona e ID opaco aleatorio. Ambos quedan autenticados junto a la versión,
sal y nonce. El selector sirve solo para pedir una clave exacta al vault, no
para confiar en el contenido antes de autenticarlo. La derivación HKDF usa un
contexto distinto del v1. Un archivo malformado se rechaza antes de consultar el
vault, y una clave antigua no disponible no provoca reintentos con otras
claves. El v1 sigue legible con su clave explícita; no hay downgrade automático.

`LabBackupVault` es un contrato para un adaptador de confianza. Debe mantener
las claves fuera de SQLite, archivos de copia y logs. La rotación compara la
generación activa que el operador observó, genera una clave de alta entropía,
y pide instalar clave y nuevo selector de forma atómica. Conserva todas las
versiones previas. Ante confirmación perdida devuelve `CommitUnknown`; el
llamador vuelve a observar la generación activa antes de tomar otra decisión.
No repite la rotación ni elimina claves automáticamente. Una exportación ya
iniciada puede terminar con la generación que seleccionó si la rotación ocurre
entre medias.

La ruta v2 usa los mismos guardas, recibos exactos, publicación sin sobrescritura y
cuarentena que la ruta de fixtures con clave explícita. Los tests rehacen el
adaptador de memoria con sus datos conservados y verifican la restauración de
una copia anterior. Esto no es una prueba de persistencia del vault del sistema,
de reinicio físico, de recuperación ante pérdida de claves, ni de custodia de
producción. El identificador y generación son observables en el archivo; no son
secretos y el flujo no imprime valores.

Quedan pendientes el adaptador seguro de cada plataforma, prueba de sus
garantías atómicas/durables, recuperación y retención coordinada de claves,
exportación con exclusión de secretos y reconciliación de borrados reales.

```sh
cargo test --locked -p ai-persistence --test backup_vault --test backup_envelope
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
```
