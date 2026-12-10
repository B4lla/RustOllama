# F16 presentación — validación diferida

8 pruebas Rust escritas, no ejecutadas. ADR-001 sigue abierto; no se ha creado una ventana gráfica.

```sh
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_presentation
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-calendar,scheduler-lab-sqlite -- -D warnings
```

Escenarios: scope, filtros, orden y páginas, worker offline/observación obsoleta, privacidad de aviso, confirmación y CAS/revisión, formulario DST/COUNT, cobertura parcial sin pendientes y errores, historial fijo. Faltan ejecución, prueba UI real, accesibilidad, traducciones, IPC, worker y notificación OS. No declarar F16 cerrado.
