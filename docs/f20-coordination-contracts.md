# Inferencia distribuida: coordinación F20

Extracción de #21 con launcher gestionado y proxy loopback mínimo. Contiene
placement y validación de resultados, supervisor por intento, journal y
lector de trazas. Los contratos de coordinación no lanzan nodos; el runner opt-in de laboratorio sí inicia procesos y puertos loopback. Los
receipts distinguen stop, observación de salida y cierre comprobado,
sin reintentar un intento de efecto incierto.

```sh
cargo test --locked -p ai-runtime-llamacpp --features rpc-journal,rpc-lab-runner
cargo clippy --locked -p ai-runtime-llamacpp --features rpc-journal,rpc-lab-runner --all-targets -- -D warnings
```

Se han trasladado timings de prefill/decode, decodificador SSE estricto,
streaming local y sus tests. El launcher de dos hosts y sus fixtures de ejecución real se han trasladado. La electrónica Intel y la red tienen
su propio alcance; no se habilita generación distribuida en el daemon.

[Guía del runner de laboratorio](rpc-two-host-lab.md).

## Selección explícita de placement

`placement_search::select` restringe los dispositivos a una lista de IDs,
valida reparto manual contiguo con el mismo evaluador de memoria y rutas que
el automático, y permite planificación exclusivamente local. La selección
automática rechaza búsquedas incompletas; ninguna propuesta concede una reserva
ni autoriza el lanzamiento. La integración con inventario autenticado, perfiles
persistentes, scheduler y UI queda pendiente.
