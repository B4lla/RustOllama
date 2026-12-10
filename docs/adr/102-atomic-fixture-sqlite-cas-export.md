# ADR-102: Copia conjunta SQLite/CAS de laboratorio

**Estado:** exportación y comprobación de un único archivo cifrado con
SQLite y sus objetos sintéticos. La restauración conjunta se describe en
[ADR-103](103-isolated-fixture-sqlite-cas-restore.md); no habilita copias de usuario.

`export_versioned_fixture_bundle` recibe explícitamente una instancia de prueba,
un destino nuevo `.sealed`, el UID del fixture y un vault de copia disponible.
El origen debe pertenecer al perfil sintético `backup-fixture` con un único
workspace `fixture-workspace`. Solo se aceptan los metadatos de base del
perfil y referencias activas y no fijadas en el namespace `artifact`.
Historial, credenciales, retiradas, tombstones, adjuntos, retención pendiente
y blobs sin referencia bloquean este flujo. Sigue siendo responsabilidad del
llamador aportar archivos sintéticos: el código no distingue secretos
dentro de bytes arbitrarios del fixture.

Durante el bloqueo cooperativo del origen, SQLite crea una instantánea
consistente con `VACUUM INTO`. El inventario se verifica antes y después en
la base capturada. Los archivos CAS referenciados se leen una vez por SHA-256
y se cotejan con longitud e identidad; no se sustituyen archivos faltantes,
corruptos o inestables. La lectura y la publicación están acotadas por el
límite de 32 MiB del sobre y 4096 referencias de prueba. Se aborta ante
staging de CAS no vacío. No publica datos a medio verificar.

El SQLite temporal de este perfil sintético se guarda en una carpeta privada
y se elimina antes de publicar. Se cierra y vuelve a abrir el sobre cifrado
en memoria para cotejar que SQLite y la lista exacta de blobs están dentro,
y solo se publica el ciphertext sin reemplazo. La revisión posterior devuelve
recibo y contadores tras autenticar, sin extraer SQLite ni abrir los archivos.
No es una garantía contra escrituras de un actor que ignore el lease, caída
del equipo, ni eliminación segura de plaintext temporal.

Las rutas de restauración SQLite anteriores rechazan sobres con CAS. Quedan
pendientes la reconciliación autenticada de borrados y el flujo de producto: copia
sin staging de plaintext, selección segura de datos reales, ACL y recuperación
de claves. Esta entrega no cambia los dos checks abiertos de PR-01.

```sh
cargo test --locked -p ai-persistence --test backup_vault fixture_bundle
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
```
