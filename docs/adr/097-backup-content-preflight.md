# ADR-097: Comprobación física previa a una copia SQLite/CAS

**Estado:** diagnóstico offline de laboratorio; no crea, publica ni autoriza
copias. D243/D244 siguen abiertas.

`lab-backup-content-preflight <directorio-privado> <máximo-referencias> <máximo-bytes>`
comprueba, bajo el mismo bloqueo de instancia y una transacción SQLite de solo
lectura, que los objetos CAS seleccionados tienen un archivo con longitud y
SHA-256 correctos. La CLI Linux deriva el UID del kernel. Se usa el esquema
actual, comprobaciones de integridad, el inventario SQLite existente y el
verificador de archivos del CAS. Solo imprime contadores, nunca rutas, IDs,
huellas ni contenido. No crea layout CAS ni cambia metadatos.

- Contabiliza referencias CAS de ámbitos activos y, para adjuntos y derivados,
  exige un vínculo exacto con un adjunto no revocado. Los tombstones, ámbitos
  retirados y referencias de adjuntos no reconocidas por el diagnóstico se
  cuentan como excluidos. Si el mismo blob tiene otra referencia elegible,
  se verifica una sola vez: la revocación no borra el contenido compartido.
- No sigue archivos ausentes ni convierte corrupción en éxito. Un archivo que
  falta y otro con bytes cambiados se cuentan por separado. Un cambio detectado
  mientras se lee, un estado de retención con sweep pendiente o un staging no
  vacío impiden emitir un resultado. No hay reparación ni limpieza automática.
- Los límites se verifican antes de leer los blobs: el primero se aplica a
  todas las referencias procesadas, incluidas las excluidas, hasta 100000; los
  bytes son la suma de candidatos únicos. Nunca se informa éxito tras truncar.
  Un candidato vacío solo significa que no hubo objetos seleccionados.

El resultado describe el almacenamiento privado de confianza durante un
bloqueo cooperativo, no la ausencia de otras copias ni una autoridad persistente.
No enumera el workspace, el vault, archivos no referenciados ni layout externo.
Seleccionar metadatos no decide qué contenido es seguro de exportar. No cambia
la política de copias sin cifrar de ADR-095, la auditoría de supresiones de
ADR-096 ni los formatos de manifest. Faltan cifrado autenticado, gestión de
claves, política real de inclusión de datos y reconciliación autenticada.

## Cómo probar

```sh
cargo test --locked -p ai-persistence --test backup_content
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
cargo build --locked -p ai-daemon
```
