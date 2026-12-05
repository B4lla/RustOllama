# Protocolo reproducible F00c / F02a (no ejecutado)

## Preparación

1. Seleccionar commit upstream, verificar licencia y binario confiable local, modelo GGUF pequeño licenciado con plantilla de chat y hashes. Registrar versión, SO, driver, hardware, memoria disponible, hash modelo/servidor/bench. No descargar automáticamente. Elegir binario CPU separado; CUDA requiere binario compatible y driver real. No ejecutar como administrador ni con datos privados. Usar host de laboratorio, directorio privado local y PATH/DLL confiables.
2. Ejecutar `llama-server --version`, `llama-server --help`, `llama-bench --help` con las rutas reales y guardar resultados. Confirmar todos los flags usados por `llama-probe` (`--model`, `--host`, `--port`, `--alias`, `--parallel`, `--no-webui`, `--api-key-file`, `--ctx-size`, `--threads`, `--n-gpu-layers`). Si falta alguno, detener y adaptar la versión, no retirar autenticación o aislamiento para hacer pasar la prueba.
3. Antes de probar el supervisor, ejecutar `llama-bench` de ese commit. Obtener del `--help` los flags correspondientes a modelo, prompt, generación, repeticiones, threads y capas GPU. Guardar comandos exactos y salida. No hay commit ni flags de benchmark fijados en esta entrega; no se asignan números de rendimiento. Matriz PLAN §5/§15: CPU, CUDA, cold/warm, prompt 512/2048/8192, decode 128/256 si modelo soporta, contexto y cuantización compatibles, 3–5 repeticiones tras warm-up. Medir RAM/VRAM con herramientas del OS y GPU; conservar datos brutos. No vaciar cachés del sistema ni desactivar pagefile para simular una carga fría.

## Probe después de baseline

Ejemplo Linux (ajustar rutas y parámetros explícitamente):

```sh
mkdir -m 700 .runtime-lab
printf '%s\n' 'Explain why the sky appears blue.' > .runtime-lab/prompt.txt
cargo run --locked -p ai-runtime-llamacpp --bin llama-probe -- chat /absolute/path/llama-server /absolute/path/model.gguf .runtime-lab cpu 19081 2048 64 2 0 120 120 < .runtime-lab/prompt.txt > .runtime-lab/events.jsonl 2> .runtime-lab/probe.stderr
```

Ejemplo PowerShell (crear carpeta nueva privada y revisar ACL antes de ejecutar; sustituir rutas):

```powershell
New-Item -ItemType Directory -Path .runtime-lab
Get-Acl .runtime-lab | Format-List
'Explain why the sky appears blue.' | Set-Content -Encoding utf8 .runtime-lab/prompt.txt
Get-Content -Raw -Encoding utf8 .runtime-lab/prompt.txt | cargo run --locked -p ai-runtime-llamacpp --bin llama-probe -- chat 'C:\runtime\llama-server.exe' 'C:\models\small.gguf' .runtime-lab cpu 19081 2048 64 2 0 120 120
$LASTEXITCODE
```

Para CUDA, sustituir binario por variante CUDA verificada, `cpu` por `cuda` y `0` por número de capas explícitamente elegido después de medir. No asumir GPU por nombre de ejecutable. Corroborar colocación de capas con diagnóstico upstream y métricas GPU. Los timings del probe incluyen overhead HTTP y cliente: `load_and_auth_ms`, `first_text_ms` y `generation_ms` no sustituyen prefill/decode del runtime. El uso de tokens se conserva solo si upstream lo reporta. `null` significa no disponible. El probe no mide memoria, no ejecuta benchmark completo y no demuestra cold/warm residente.

## Pruebas negativas reales requeridas

- Modelo inválido/truncado, binario no ejecutable, puerto ocupado, clave no aceptada, timeout de carga/generación, Ctrl+C durante carga y decode, cierre abrupto, salida SSE incompleta, proceso caído, OOM y siguiente intento. Verificar no quedan procesos/puertos/archivos de clave. No provocar OOM peligroso en equipo de trabajo; usar límites controlados. Registrar exit code y evidencia del OS. El probe actual no garantiza recolección de descendientes ni recuperación de huérfanos.
- Probar que puerto solo escucha en 127.0.0.1, que una generación sin clave falla y que no se transmiten prompts por LAN. No usar API para datos sensibles; egress y socket ownership son gates pendientes.
- Repetir CPU y CUDA en los equipos reales. F00c no se cierra con tests sintéticos. Registrar resultados con `benchmarks/local-runtime-result.template.json`, copiar a archivo nuevo por run. Los campos nulos no son mediciones. No mezclar solicitudes independientes con inferencia distribuida.
