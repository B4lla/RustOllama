# ADR-092: Guardado y recuperación local de sesiones de proveedores

La persistencia reutiliza el catálogo SQLite v22 y su vínculo inmutable
entre sesión lógica, cuenta, época, revisión de capacidad y referencia
opaca de hilo. Este incremento no añade tablas, dependencias, credenciales
ni tráfico de red. No conecta Codex o Claude ni reanuda un turno.

- Guardar de nuevo la misma sesión, cuenta, época, revisión y referencia
  devuelve éxito si el vínculo sigue vigente en SQLite. El guardado original
  no se reescribe. Si una parte difiere, o el vínculo dejó de estar vigente,
  se rechaza; no se sustituye por otra cuenta, época o revisión.
- La recuperación devuelve el vínculo guardado y su estado local:
  guardado, sesión cerrada, cuenta revocada, capacidad caducada o
  reemplazada, fecha aún no observada o metadatos no disponibles.
  Se conservan las referencias históricas, pero nunca constituyen una
  propuesta automática de reconexión ni autorización. La consulta tiene
  ámbito del propietario y el listado usa páginas ordenadas por ID de sesión.
- La CLI Linux de diagnóstico sólo lista el ID local de sesión, el proveedor y
  el estado. No imprime IDs de cuenta, referencias de hilo ni de credencial.

Para inspeccionar un directorio con sesiones ya guardadas por la API:

```sh
cargo build --locked -p ai-daemon
./target/debug/ai-daemon lab-list-provider-sessions <directorio-privado>
./target/debug/ai-daemon lab-provider-session <directorio-privado> <id-sesión>
```

Para reproducir el guardado, la reapertura, los rechazos y la salida
redactada con datos sintéticos:

```sh
cargo test --locked -p ai-persistence --test extensions_providers provider_session_receipt_recovers_without_rebinding
cargo test --locked -p ai-daemon --test smoke provider_session_inspection_does_not_print_provider_handles
```

Quedan fuera la vinculación a la UI, la autenticación real, la reanudación
de procesos, el tratamiento de credenciales y los comandos de diagnóstico
nativos en Windows. Las pruebas del almacén no sustituyen esos requisitos.
