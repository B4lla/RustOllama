# F17 — perfiles nombrados y restablecimiento selectivo

D19/D140. Reset por lista explícita de campos de la allowlist (Field::ALL disponible para una selección total explícita). Preview sólo lectura, resolución con exclusión de override actual y comparación del valor heredado resultante, incluyendo ámbito. No inventa defaults si el global queda unset; verifica combinaciones contexto/output/margen, no toca credenciales, herramientas, permisos, historial o jobs. Fingerprint separado de import, snapshot anterior/proyectado, scope/UID/campos; apply revalida ambos snapshots en la misma transacción, elimina únicamente overrides exactos, comprueba estado resultante y rollback ante conflicto. Cambios de ancestros posteriores requieren revalidación; no elimina preferencias de ámbitos hijos. Sin schema avanzado sólo tema/idioma. No detecta ABA de valores en preferencias existentes.

Perfiles nombrados owner-wide, ID explícito, nombre visible, perfil portable tipado, digest y revisión monotónica. CRUD con preview/confirmación, límite candidato 128 registros por propietario incluyendo tombstones; borrado lógico limpia payload/nombre/digest y retira ID, no borrado físico. Nombre no único; IDs distinguen registros. Lectura/listado no expone registros de otro owner. Guardado no activa perfil; aplicación a scope elegido reusa preview de settings, verifica revisión y contenido del perfil y preferencias de destino dentro de la misma transacción. No reautoriza seguridad ni eleva budgets, no guarda claves. El límite con tombstones requiere política de mantenimiento antes de uso extensivo; no auto-purge. UID y aprobación siguen siendo atestaciones del host autenticado.

Fragmento SQL añadido al mismo advanced_preferences.sql sin numerar; sin cambios a migraciones de producto. Integrar tras PR #1 y revisar inventario backup/restore, revocación owner, integridad, cuotas, acceso concurrente y cambios de esquema; no activar en instalaciones existentes de forma ad hoc. Reutiliza transacción de settings, ninguna dependencia nueva. Pendiente conexión UI/daemon/IPC y consumo runtime. 

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-persistence --lib profile_reset_tests
cargo test --locked -p ai-persistence --lib advanced_tests
cargo test --locked -p ai-persistence --test portable_settings
cargo clippy --locked -p ai-persistence --all-targets -- -D warnings
```
Seis pruebas escritas, no ejecutadas; marketplace Registry sigue pendiente. F17 no cerrada.

## Integración offline Linux

Cinco comandos del daemon enlazan export/import y reset selectivo con la autoridad local existente (checked_directory, UID OS, Instance lease). Entrada de import stdin acotada 16 KiB y parseada antes de abrir DB. Preview muestra diff tipado/fingerprint; apply recomputa review bajo lease y exige fingerprint exacto, sin exponer texto inválido ni secretos. Export JSON stdout. Reset campos allowlist; no reset de jobs/datos/permisos. Dos pruebas de procesos escritas, no ejecutadas; configuración básica no requiere schema staged. Avanzadas, perfiles nombrados, Windows, UI y runtime siguen abiertos. No se declaran objetivos de producto cerrados.

## Integración de perfiles nombrados

Ocho comandos offline Linux conectan listado, lectura, creación/actualización, retirada y aplicación selectiva de perfiles con las transacciones existentes. UID del SO, checked_directory, Instance lease, JSON portable acotado y fingerprint externo específico de operación. Los previews recomputan revisión actual y no imprimen el hash interno de import al aplicar perfil. Guardar o retirar un perfil no cambia settings activos. La lectura efectiva por ámbito muestra procedencia e indicador de schema avanzado; funciona también si no hay overrides. Los perfiles nombrados siguen indisponibles hasta migración coordinada PR #1; no se instala schema en runtime. Sin UI/Windows ni validación ejecutada en este incremento, por petición de sólo desarrollo.
