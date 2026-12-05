# F04 — Prueba local de archivos (no producto)

Requisitos: Rust fijado por el proyecto, lockfile generado/revisado y build correcto. Usar un directorio de origen descartable, privado, sin secretos, en disco local, sin symlinks, junctions, mounts especiales, hardlinks ni editores/otros escritores abiertos. Directorio de control privado y separado (uno por raíz); checkpoints JSON contienen el texto anterior, **no cifrado**. No usar un repo de trabajo real ni ejecutar estas operaciones desde un agente o un servicio. Las pruebas siguientes son instrucciones reproducibles, no evidencia de ejecución.

Linux (bash, desde raíz del código):

```sh
cargo generate-lockfile
cargo test --locked -p ai-workspace
LAB=$(mktemp -d)
mkdir "$LAB/project" "$LAB/control"
printf 'uno\r\ndos\r\n' > "$LAB/project/file.txt"
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" list
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" read file.txt 0 100
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" search file.txt dos 10
BEFORE=$(sha256sum "$LAB/project/file.txt" | cut -d' ' -f1)
printf 'nuevo\r\n' | cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" replace file.txt "$BEFORE"
# Copiar el checkpoint de la salida JSON, no el hash del contenido.
cargo run --locked -p ai-workspace --bin workspace-probe -- "$LAB/project" "$LAB/control" rollback <checkpoint-sha256>
```

Sustituir `<checkpoint-sha256>` por su valor antes de ejecutar. En Windows, elegir un directorio NTFS privado con ACL revisadas y rutas absolutas; `Get-FileHash -Algorithm SHA256` en minúsculas para el hash. Usar `cmd /c` con redirección binaria desde un archivo UTF-8 de prueba para no cambiar CRLF/encoding mediante la pipeline PowerShell. No ejecutar escritura en Windows sobre un proyecto real: validar junctions, case alias, ACL, streams alternativos, locks y preservación de metadata primero.

## Casos negativos

- Leer `../outside`, `.env`, `.git/config`, `src/NUL.txt`, path absoluto, ADS, symlink/junction o hardlink Unix: rechazar.
- Hash incorrecto antes de `replace`: no modificar archivo ni crear checkpoint nuevo.
- Cambiar archivo después de un replace completado y antes de rollback: debe rechazar sin revertir cambios humanos.
- Corromper el JSON de checkpoint, intentar usarlo con otra raíz o bloquear el mismo control dir: rechazar.
- Binario NUL, UTF-8 inválido, archivo mayor a 1 MiB o corte de rango dentro de un codepoint: rechazar. Se conserva la secuencia exacta de bytes del texto.
- En error de escritura o salida, no repetir automáticamente; verificar hash del archivo y checkpoint disponible. No se promete durabilidad Windows ni protección ante escritores externos simultáneos.

## Alcance no cubierto

No hay proyecto persistente/multi-root, watcher, .gitignore, búsqueda global/regex, lectura streaming de archivo grande, editor, undo de buffer, diffs/hunks, patch unificado, create/move/delete, snapshot coherente multiarchivo, sync remota, CAS de workspace ni leases. Los nombres excluidos son una precaución limitada, no detección de secretos. No se permite cargar checkpoints en prompts ni transferirlos. La identidad de la raíz es su path canónico en este prototipo, no un ID de autorización persistente. El directorio de control puede acumular archivos; no hay cuota global ni GC. Resolver F01 antes de integrar, y F04b/c sólo según dependencias de PLAN.md.
