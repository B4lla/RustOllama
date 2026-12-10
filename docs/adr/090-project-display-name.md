# ADR-090 — Nombre editable en el catálogo local de proyectos (F01)

Se amplía el [ADR-037](037-offline-project-catalog.md). La migración 42
añade una tabla de presentación con clave foránea `(owner_id, project_id)`.
No reescribe proyectos existentes: si no tienen un nombre, se muestra el ID.
Los nombres no son únicos y no son permisos, rutas ni identificadores.
El nombre admite de 1 a 256 bytes UTF-8 sin controles ni espacios exteriores.
Este límite protege la CLI de diagnóstico; no fija un requisito de interfaz.

Cambiar el nombre es una operación atómica, limitada al propietario vinculado
y a proyectos y workspaces activos. Se conservan las referencias de
conversaciones y sesiones aunque cambie el nombre. La retirada sigue siendo
lógica, con confirmación en CLI; si quedan conversaciones activas, se rechaza.
Con el proyecto retirado, el último nombre queda visible como histórico, no
puede editarse y no se reutiliza el ID. No se toca el árbol de archivos.
Las restricciones de backup de fixtures permanecen; el inventario incluye la
tabla nueva. La migración sólo se aplica con `upgrade` en bases existentes.

## Probar el catálogo desde Linux

Ejecutar sobre un directorio nuevo y privado:

```sh
dir="$(mktemp -d)"
cargo build --locked -p ai-daemon
daemon=./target/debug/ai-daemon
"$daemon" bootstrap "$dir"
"$daemon" bind-local-owner "$dir" local
"$daemon" lab-create-workspace "$dir" ejemplo
"$daemon" lab-create-project "$dir" p1 ejemplo
"$daemon" lab-rename-project "$dir" p1 'Mi proyecto'
"$daemon" lab-list-projects "$dir" ejemplo
"$daemon" lab-retire-project "$dir" p1 --confirm
"$daemon" lab-list-projects "$dir" ejemplo
"$daemon" check "$dir"
```

La API de persistencia se prueba con
`cargo test --locked -p ai-persistence --test catalog --test migration_atomicity`.
La CLI se prueba con
`cargo test --locked -p ai-daemon --test smoke offline_project_catalog_lifecycle`.
No incluye IPC de producto, catálogo gráfico, autorización de aplicación,
importación de carpetas ni comandos nativos de catálogo en Windows.
