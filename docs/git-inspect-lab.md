# F08 laboratorio de inspección Git

No abre repositorios ni ejecuta comandos Git. Recibe capturas binarias completas de un operador que controla el repo y ya ha comprobado el código de salida. No interpretar stdout de un proceso fallido, cancelado o limitado, aunque termine en NUL. El formato Rust de debug no es una API estable ni UI de producto. Las rutas aparecen como arrays numéricos de bytes para evitar pérdida de encoding e inyección de terminal; nunca se usan para abrir archivos. OID/branch/paths no son permisos.

## Pruebas independientes

En Linux, desde la raíz, con Git y Python 3 instalados:

```sh
python scripts/validation/git_fixture_contract.py
```

El script crea repos privados efímeros y verifica las nueve capturas versionadas. No utiliza el repositorio de la aplicación para hacer reset/merge. `--write` regenera fixtures explícitamente; revisar cambios antes de versionar. Las capturas son de Git 2.47.3 Linux con SHA-1 y fechas fijas; versiones/config diferentes pueden requerir revisión. `.gitattributes` evita alterar sus NUL o saltos de línea en Windows. Las pruebas unitarias adicionales de SHA-256, submódulo y bytes no UTF-8 son sintéticas.

## Módulo Rust

Tras resolver Cargo.lock y toolchain (ver README):

```sh
cargo test --locked -p ai-git-inspect
cargo clippy --locked -p ai-git-inspect --all-targets -- -D warnings
cargo run --locked -p ai-git-inspect -- status --show-output < crates/git-inspect/tests/fixtures/dirty.status
cargo run --locked -p ai-git-inspect -- changes --show-output < crates/git-inspect/tests/fixtures/staged.changes
cargo run --locked -p ai-git-inspect -- numstat --show-output < crates/git-inspect/tests/fixtures/working.numstat
```

En PowerShell, usar `Start-Process -RedirectStandardInput` con el binario compilado y argumentos equivalentes (no `Get-Content |`, que puede transformar bytes). Ejemplo:

```powershell
cargo build --locked -p ai-git-inspect
$p = Start-Process -FilePath .\target\debug\ai-git-inspect.exe -ArgumentList 'status','--show-output' -RedirectStandardInput .\crates\git-inspect\tests\fixtures\dirty.status -NoNewWindow -Wait -PassThru
if ($p.ExitCode -ne 0) { throw 'Parser failed' }
```

## Contratos de captura

Solo en un repo de prueba propio, confiable y descartable, con ejecutable/config confiables. No son comandos seguros para repos externos; no automatizar en el agente. En Bash, estando dentro del repo de prueba, elegir directorio de captura fuera del árbol con permisos privados:

```sh
# $capture debe ser un directorio existente privado, fuera del repo.
git --no-optional-locks status --porcelain=v2 --branch -z --untracked-files=all > "$capture/status.bin" || exit 1
git diff --no-ext-diff --no-textconv --find-renames --name-status -z --cached -- > "$capture/staged.bin" || exit 1
git diff --no-ext-diff --no-textconv --find-renames --name-status -z -- > "$capture/working.bin" || exit 1
git diff --no-ext-diff --no-textconv --find-renames --numstat -z -- > "$capture/stats.bin" || exit 1
# Solo si existe una rama local base y HEAD tiene commit:
base=$(git merge-base HEAD base) || exit 1
git diff --no-ext-diff --no-textconv --find-renames --name-status -z "$base" HEAD -- > "$capture/branch.bin" || exit 1
```

El conteo `branch.ab` se refiere al upstream local conocido por Git; no afirma sincronización de un remoto. El parser admite conteos no disponibles, y no confunde conflicto con modificación ordinaria. Un diff vacío es válido, pero status sin cabeceras no. Numstat binario es un estado explícito sin números de líneas. No se combinan capturas ni se deduce una revisión atómica. No se admiten listados de directorio colapsados (por eso `--untracked-files=all`); no pedir `--ignored` en el contrato de prueba. No se implementa diff unificado, ni se abre contenido de archivos, ni se modifica índice/HEAD.

Ver ADR-009 y decisiones pendientes antes de implementar ejecución, revisión de hunks, locks, worktrees, rollback, stage, commit o integración con proveedores.
