# F11c artefactos

18 pruebas nuevas escritas, no ejecutadas. Sin nuevas dependencias. Sin navegador, procesos, red, ejecución, CSP, sandbox ni IPC reales.

```sh
cargo test --locked -p ai-tool-broker --test artifact_preview --test browser_fetch --test web_policy
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```

F11c sigue abierta; resolver toolchain/lockfile y F05/F09/F06b antes de aceptación.

Ampliación F11c: origen e ID de revisión únicos en el Pool incluso entre Gate distintos; alias de directorios por casefold rechazados, no renovar evidencia ya expirada, inicio/idle acotados, máximo 256 recursos servidos/8 MiB acumulados por preview, mismatch de hash cuarentena. Calculator nativa de enteros acotados con inputs/rango/paso, DAG de operaciones tipadas sin eval, cambios atómicos y revisión local. Export de un archivo nuevo exclusivamente con Write/Ask y aprobación distinta, source/destino/policy/scope/TTL exactos, create-new verificado, Unknown/reconcile sin replay. No escritura/ejecución física, UI, ZIP o publicación. Seis pruebas adicionales escritas, no ejecutadas; integración F06b, host y journal pendientes. Límites provisionales.
