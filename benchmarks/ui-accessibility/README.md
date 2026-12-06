# F00a · comprobación de Windows UI Automation

Cada ejecutable abre una ventana nativa de 480 × 240 con el texto `F00a semantic heading`. El probe busca ese nombre en el árbol de Windows UI Automation y cierra únicamente el proceso que inició. Este escenario comprueba la exposición de un elemento semántico. Los prototipos comparables y los escenarios de lector, teclado, IME y rendimiento se definen en el protocolo F00a. [Protocolo de comparación](../../docs/performance/UI_SPIKE.md)

Ejecutar desde la raíz en una terminal de desarrollo MSVC x64 con Windows SDK. Las dos compilaciones se verifican con Rust 1.100.1 y los lockfiles aislados de este directorio.

```powershell
rustc +stable --version
$env:CARGO_PROFILE_DEV_DEBUG = '0'
foreach ($candidate in @('gpui', 'floem')) {
    $probeManifest = "benchmarks/ui-accessibility/$candidate/Cargo.toml"
    cargo +stable fetch --locked --target x86_64-pc-windows-msvc --manifest-path $probeManifest
    if ($LASTEXITCODE -ne 0) { throw "Cargo fetch failed for $candidate" }
    cargo +stable build --locked --offline --target x86_64-pc-windows-msvc --manifest-path $probeManifest --target-dir "target/ui-accessibility/$candidate"
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed for $candidate" }
}
```

En una sesión gráfica de Windows, ejecutar con Windows PowerShell para cargar el cliente UI Automation de .NET.

```powershell
powershell.exe -NoProfile -STA -File benchmarks/ui-accessibility/measure-uia.ps1 -Executable target/ui-accessibility/gpui/x86_64-pc-windows-msvc/debug/f00a-gpui-zed-check.exe -WindowTitle 'F00a GPUI'
powershell.exe -NoProfile -STA -File benchmarks/ui-accessibility/measure-uia.ps1 -Executable target/ui-accessibility/floem/x86_64-pc-windows-msvc/debug/f00a-floem-check.exe -WindowTitle 'F00a Floem'
```

## Recorrido compartido de chat

Pasar `--chat` a cualquiera de los dos ejecutables con la ruta al mismo `messages.jsonl` del generador de fixtures. Se abre una ventana de 780 × 520 con desplazamiento dentro de la página. `Previous`, `Next`, `PageUp` y `PageDown` cambian de página y reinician el desplazamiento al principio.

El lector común usa el JSONL persistido como fuente de solo lectura y decodifica hasta 100 mensajes por página. Conserva los offsets de las páginas visitadas para volver atrás. El primer arranque lee la primera página y comprueba si hay más datos. Si una página posterior es inválida, se conserva la página ya visible y se muestra el error. El recorrido conserva saltos de línea y texto multilingüe y muestra el Markdown como texto del fixture.

```powershell
cargo run --locked -p ai-cli -- perf fixtures benchmarks/generated
powershell.exe -NoProfile -STA -File benchmarks/ui-accessibility/measure-chat.ps1 -Executable target/ui-accessibility/gpui/x86_64-pc-windows-msvc/debug/f00a-gpui-zed-check.exe -Fixture benchmarks/generated/messages.jsonl -Candidate GPUI
powershell.exe -NoProfile -STA -File benchmarks/ui-accessibility/measure-chat.ps1 -Executable target/ui-accessibility/floem/x86_64-pc-windows-msvc/debug/f00a-floem-check.exe -Fixture benchmarks/generated/messages.jsonl -Candidate Floem
```

La comprobación automática de paginación envía las dos teclas a la ventana que inició y observa las transiciones `1-100 → 101-200 → 1-100` en su título.

Para seleccionar un mensaje, pulsar su fila. `Copy` y `Ctrl+C` copian la fila seleccionada, incluida la cabecera con ID y rol. Cambiar de página correctamente borra la selección. La selección de fragmentos de texto, la interpretación de Markdown, IME y las mediciones de §13.2 quedan pendientes. La selección por fila y la copia están implementadas con validación en Windows diferida.
