# ADR-103: Restauración conjunta SQLite/CAS en un destino aislado

**Estado:** ida y vuelta cifrada para el perfil sintético de ADR-102. No es
una importación de datos de usuario ni habilita la restauración de producto.

`restore_versioned_fixture_bundle` exige el recibo de una revisión previa,
el vault de la generación original, el UID explícito del fixture y un
directorio privado sin contenido que no sea su lease. El origen y el destino
no pueden coincidir ni estar uno dentro de otro. Nunca abre el origen como
base de datos ni modifica el archivo cifrado.

1. Autentica el sobre y compara el recibo antes de extraer. El SQLite
   se abre en solo lectura en un staging privado y se comprueba su integridad.
   Compara las definiciones SQL (incluidos triggers y restricciones) con una
   base en memoria recién construida por el registro de migraciones.
2. El mismo guard de exportación rechaza historial, tombstones, adjuntos,
   ámbitos ajenos y otras tablas con datos. Exige igualdad de la lista de
   objetos entre SQLite y el sobre (hash y longitud), no solo del recuento.
   Cada archivo de staging se escribe sin reemplazo, se sincroniza y se
   vuelve a cotejar en disco. Revalida el archivo cifrado antes de publicar.
3. Reserva el directorio CAS mediante creación exclusiva. Bajo el mismo
   lease instala primero sus directorios y luego publica SQLite sin reemplazo.
   SQLite actúa como marcador de apertura. Si la publicación se interrumpe
   antes, ni el bootstrap ni la restauración sobre ese destino bloqueado
   se reintentan por su cuenta. Usar otro destino privado vacío; no borrar
   ni reutilizar el anterior sin revisión explícita.

**Límites:** se valida el orden y la exclusión para procesos que respetan
el lease, no una transacción global frente a cortes de alimentación, ni la
durabilidad del directorio en Windows. Si falla el sync después de publicar,
no se declara rollback. Un corte puede dejar archivos sintéticos en staging
o en el CAS sin SQLite. Windows no certifica ACL/owner en esta fase. El
llamador debe aportar archivos sintéticos; no se buscan secretos en bytes
arbitrarios.

**Para cerrar los checks de producto (D243/D244):** selección positiva de
datos reales y exclusión de secretos, custodia y rutas locales verificadas
por plataforma, y conservación de borrados/revocaciones contra un estado
vigente autenticado antes de publicar. Mantener el destino activo intacto.
D17 requiere también automatización, rotación y pruebas de fallos. Las
pruebas de laboratorio no autorizan marcar esos checks.

```sh
cargo test --locked -p ai-persistence --test backup_vault fixture_bundle
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
```

En Windows se añade la ida y vuelta tras rotar y reabrir el vault DPAPI:

```powershell
cargo test --locked -p ai-persistence --test backup_vault_windows dpapi_current_user_restores_combined_fixture_after_key_rotation
```
