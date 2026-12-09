# F15c/d — gateway de delegación local

13 pruebas nuevas escritas, no ejecutadas: sesión/idempotencia, Off/auto, schema y test profile, blocking, wait, preguntas consolidadas, safe point/lease, timeout y tareas independientes, export, pérdida de autoridad.

```sh
cargo test --locked -p ai-agent-core --test delegation_gateway --test orchestration --test delegation
cargo clippy --locked -p ai-agent-core --all-targets -- -D warnings
```

Resolver toolchain/lockfile primero. Sin ejecución ni proveedor, red, MCP, modelo o nodo físico. No demuestra ahorro de cuota/tokens/latencia, autenticación, permisos, redacción o suspensión. F15c/d siguen abiertas.

Endurecimiento F15c/d: instancia monotónica local en handles/admission/answer, rechaza reviews de gateway anterior; respuesta válida deja resume pendiente hasta receipt exacto de contexto materializado, deadline original sin extensión y cancelación selectiva si expira. Notificación de pérdida conserva reserva y blocking surface no abre otro job hasta cleanup. Export range incluye sesión/handle/result/artefact evidence/expiry y deniega digest ambiguo. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de materializar contexto, autenticar, persistir y efectuar parada/transferencia.
