# Fixtures y benchmarks

`cargo run --locked -p ai-cli -- perf fixtures benchmarks/generated` genera una carga sintética reproducible, no un benchmark ejecutado. Destino nuevo, padre existente. Si falla, se conserva salida parcial sin `COMPLETE.txt`; inspeccionar y elegir otro destino. No apuntar a carpetas de terceros.

Entradas: JSONL 10k mensajes, árbol 100×100 archivos, diff 5k líneas de cambios (más cabeceras), código Rust de 2 MiB, 10k líneas ANSI. `COMPLETE.txt` identifica formato v1, no certifica durabilidad frente a pérdida eléctrica ni validez de rendimiento. El generador no inicia modelos ni UI. Fixtures generadas se excluyen de Git.

Seguir `docs/performance/UI_SPIKE.md` para recopilar evidencia real. Ningún resultado disponible actualmente; no crear JSON con métricas de ejemplo que puedan confundirse con medidas.
