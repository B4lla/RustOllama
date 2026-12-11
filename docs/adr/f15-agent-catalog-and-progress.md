# F15: catálogo de subagentes y estado del coordinador

**Alcance:** núcleo en memoria, bajo un supervisor de confianza. No expone un
endpoint ni arranca procesos. La persistencia offline se describe en [el ADR posterior](f15-durable-agent-catalog.md).

- El supervisor puede crear, listar, editar y quitar perfiles en el ámbito
  exacto de una conversación. Cada mutación exige la revisión vigente y no
  modifica nada si otro cambio se ha adelantado.
- Un perfil fija rol, nombre de modelo local, herramientas permitidas y
  selección automática o nodo concreto del inventario de confianza.
  Al abrir una ejecución se eligen perfiles explícitos y se congelan; los
  cambios posteriores son para ejecuciones nuevas. El host debe usar un
  epoch fresco por instancia. Quitar un perfil no cancela ni revoca trabajos
  ya abiertos.
- Las herramientas quedan limitadas a lectura y búsqueda, según la
  intersección del perfil con los permisos del padre. Ni el rol ni la
  configuración conceden autoridad. Un nodo fijado no se sustituye si está
  caído, incompatible o sin capacidad; tampoco se puede saltar la selección
  manualmente desde otra propuesta. La reserva externa y la aprobación del
  gateway siguen siendo necesarias.
- El supervisor puede consultar tarea, agente, rol, estado, último nodo,
  presupuesto de tokens, tokens reportados y si la plaza sigue retenida.
  Un informe ausente deja uso desconocido, nunca cero. La vista no expone
  texto, artefactos, datos de proveedor ni la reserva; no mide memoria física.
- Los seis casos nuevos cubren CRUD y copia congelada, ámbito/revisión y
  permisos, límites, pin durante selección y reserva, pérdida vs. liberación
  y el flujo catálogo → gateway → revisión → plan. El plan no arranca el
  subagente. No verifica ejecución física local/remota ni clientes nativos.

Desde esta rama histórica sin lockfile versionado, generar uno local antes
de validar. El generado no se incluye aquí para no sustituir el de
`develop` durante la integración.

```sh
cargo generate-lockfile
cargo test --locked -p ai-agent-core
cargo build --locked -p ai-agent-core
```

Siguen pendientes catálogo persistente y consumidor de producto, identidad
del supervisor, procesos de ejecución y cancelación, y contadores físicos.
Consultar D115–D120 y ADR-054/055 para los contratos previos.
