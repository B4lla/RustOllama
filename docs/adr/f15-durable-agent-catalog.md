# F15: catálogo de perfiles entre procesos

El supervisor conserva el catálogo como JSON v1 y lo vuelve a abrir con la
política de herramientas vigente. El archivo incluye revisión y huella del
ámbito exacto (owner, workspace, proyecto y chat). La huella comprueba
coincidencia, no autentica al usuario. Los tipos y límites se vuelven a
validar al leer; una versión no admitida, ámbito distinto, campos ajenos,
duplicados o permisos fuera del máximo bloquean la operación. No se guardan
tareas, grants, sesiones de proveedor, tokens ni datos de ejecución.

El adaptador del daemon es **Linux, offline y de laboratorio**. Usa un
directorio privado dedicado y no escribe en la instancia SQLite. Las altas,
ediciones y bajas requieren la revisión esperada. Bajo un lock exclusivo
cooperativo, publica el archivo completo mediante temporal privado en el
mismo directorio, con sincronización antes de renombrar y del directorio
después. Si falla esta última, el resultado queda incierto y se debe
consultar la revisión antes de reintentar. Inicializar por segunda vez no
reemplaza el catálogo. Si el catálogo está corrupto se conserva intacto.

No se protege de un proceso hostil con el mismo UID, sustitución deliberada
por versiones antiguas o almacenamiento remoto indebidamente configurado.
No es un almacén de credenciales; no coloque secretos en campos libres. Un
temporal huérfano no se abre como catálogo. No hay recuperación automática
de tareas, persistencia en el producto, ACL Windows o integración con el
backup general todavía. El [historial terminal](f15-terminal-delegation-history.md)
es un archivo separado y solo de consulta.

Ejemplo de uso local y aislado:

```sh
dir="$(mktemp -d)"
cargo build --locked -p ai-daemon
target/debug/ai-daemon lab-agent-catalog init "$dir" owner workspace project chat
printf '%s\n' '{"id":"lector","role":"reviewer","local_model":"fixture","tools":["read"],"node":{"pinned":8}}' |
  target/debug/ai-daemon lab-agent-catalog create "$dir" owner workspace project chat 0
target/debug/ai-daemon lab-agent-catalog show "$dir" owner workspace project chat
# Dar explícitamente la revisión observada y --confirm para borrar:
target/debug/ai-daemon lab-agent-catalog remove "$dir" owner workspace project chat 1 lector --confirm
```

En la rama histórica sin lockfile: primero `cargo generate-lockfile`.
Pruebas: `cargo test --locked -p ai-agent-core` y
`cargo test --locked -p ai-daemon --test agent_catalog --test smoke --test crash_recovery`.
