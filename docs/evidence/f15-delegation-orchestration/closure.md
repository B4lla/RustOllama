# F15/F15a/F15b — orquestación

Desarrollo sin ejecución. 15 pruebas Rust nuevas escritas: atomic batch, remote-first, manual y exclusions, reserva exacta y confirmación, exclusión por nodo y pérdida, fan-in y snapshot, evidence/release, patch y límites, revocación y plazo, scope/review, usage no confirmado.

```sh
cargo test --locked -p ai-agent-core --test orchestration --test delegation
cargo test --locked -p ai-agent-core
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. No ejecutado; no probaría reserva física, calidad, identidad ni aislamiento real. F15/F15a/F15b siguen abiertas y F19b necesita runner y enlace real.

Endurecimiento: reserva ligada también a scope/parent, evidence exacta de candidato, worker, backend y quality policy; cancel individual sin detener tareas independientes; advance aplica vencimiento de reserva aun sin expire explícito, conserva slot hasta release. Tres pruebas adicionales escritas, no ejecutadas.
