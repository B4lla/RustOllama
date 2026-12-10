# ADR-093: Guardado atómico de preferencias por propietario

El almacén SQLite v10 ya soportaba tema e idioma por clave. Este cambio
añade una operación de guardado para uno o ambos valores del mismo ámbito
y devuelve la configuración efectiva en la misma transacción. No añade
migraciones, valores predeterminados ni preferencias que admitan secretos.

La consulta conjunta devuelve tema e idioma con el ámbito del que vienen:
sesión, proyecto, workspace o global (en ese orden de precedencia). Si un
valor no está configurado en la cadena, se devuelve como no establecido.
`inherit` elimina sólo el valor local; `keep` lo deja intacto.
El tema `system` es un valor explícito, distinto de heredar. Se rechazan
parches vacíos, claves repetidas y ámbitos ausentes, ajenos o retirados.
Si falla el segundo guardado, se revierte también el primero. Las
operaciones de una sola clave siguen disponibles.

## Reproducción en Linux

```sh
cargo build --locked -p ai-daemon
dir="$(mktemp -d)"
daemon=./target/debug/ai-daemon
"$daemon" bootstrap "$dir"
"$daemon" bind-local-owner "$dir" local
"$daemon" lab-create-workspace "$dir" w
"$daemon" lab-create-project "$dir" p w
"$daemon" lab-apply-preferences "$dir" global global dark en
"$daemon" lab-apply-preferences "$dir" project p system es
"$daemon" lab-preferences "$dir" project p
"$daemon" lab-apply-preferences "$dir" project p inherit keep
"$daemon" lab-preferences "$dir" project p
```

La última consulta devuelve tema oscuro global e idioma español del
proyecto. Pruebas:
`cargo test --locked -p ai-persistence --test owner_preferences` y
`cargo test --locked -p ai-daemon --test smoke offline_project_preferences_save_both_keys_and_show_sources`.
No añade edición desde la interfaz, credenciales, hot reload ni comandos
nativos de preferencias en Windows.
