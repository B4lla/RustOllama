# F16 — Validación diferida de calendario y reprogramación

Código y 18 pruebas Rust escritos, no ejecutados. Resolver toolchain y Cargo.lock siguiendo F00; dos dependencias opcionales fijadas requieren verificación de resolución/MSRV y auditoría.

```sh
cargo test --locked -p ai-agent-core --test scheduler --test scheduler_reschedule
cargo test --locked -p ai-agent-core --features scheduler-lab-calendar,scheduler-lab-sqlite --test scheduler_calendar --test scheduler_reschedule --test scheduler --test scheduler_durable
cargo clippy --locked -p ai-agent-core --all-targets --features scheduler-lab-calendar,scheduler-lab-sqlite -- -D warnings
python -B scripts/validation/f16_projection_contract.py
```

Escenarios: Madrid gap/overlap, límite UTC dentro del fold, UNTIL antes de gap, versión TZDB y política Reject, cambio TZ, leap day/fin de mes, COUNT global/UNTIL, límites/preview, intervalos semanales, materialización y scheduler, gracia/pausa, claim atrasado, revisión obsoleta, bloqueo activo/Unknown, nueva revisión pausada y dos lados de reprogramación en una generación SQLx. Probar límites i64, transición de reloj y suspensión real, DST con reglas IANA fijadas, coste de scan/TZDB, concurrencia real y migración. No se ha persistido RRULE/linaje ni se han habilitado automatizaciones. No cerrar F16 ni usar datos reales.
