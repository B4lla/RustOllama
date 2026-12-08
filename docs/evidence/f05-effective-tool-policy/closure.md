# Validación diferida F05

Resolver lockfile y toolchain antes de ejecutar:

```sh
cargo test --locked -p ai-persistence --test effective_tool_policy
cargo test --locked -p ai-persistence --test tool_authority
cargo test --locked -p ai-tool-broker
cargo clippy --locked --workspace --all-targets
```
Pruebas escritas: deny por defecto, ancestor veto, ask sensible, target exacto, replay/TTL, policy drift, scope ajeno, legacy hash, clock y connector excluido. Añadir pruebas ancestry workspace/project, carrera e integración de actor/clock antes de dispatch. Sin ejecución ni fase aceptada.
