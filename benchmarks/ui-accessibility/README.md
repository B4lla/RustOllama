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
