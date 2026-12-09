# F18 — Node Agent (laboratorio independiente)

F02 no aceptada; no integrar este binario con daemon, cluster ni runtime. `ai-node-agent inventory` es un diagnóstico local explícito y de una sola ejecución. No abre sockets ni instala servicios ni arranca procesos externos. El contrato de supervisor está separado y no es usado para lanzar procesos.

## Reproducción

Tras resolver Cargo.lock y gates de toolchain:

```sh
cargo test --locked -p ai-node-agent
cargo run --locked -p ai-node-agent -- inventory
python scripts/validation/f18_host_observation.py
```

En Windows x64 se esperan OS/arquitectura, `available_parallelism` y AVX2/FMA detectados por Rust; memoria y aceleradores serán `null`. En Linux se leen `/proc/meminfo`, `/proc/self/cgroup`, `/proc/self/mountinfo` y memory.max/current en los ancestros visibles del cgroup v2 canónico. No usa `MemFree` como sustituto, no anuncia RAM instalada, no confunde `max` con cero y no suma memoria compartida. No soporta aún mounts alternativos o raíces parciales; si falta un fichero en cualquier ancestro visible devuelve N/D. Los límites ocultos por namespaces, los cambios concurrentes y reservas OS no pueden deducirse. No usar la observación como garantía de asignación. `reservable_bytes` y backends siempre N/D hasta medición y políticas reales.

El módulo puro distingue memoria dedicada, compartida y desconocida de descriptores futuros suministrados por un adaptador confiable; sumar IDs distintos exige que el adaptador haya verificado ausencia de alias físicos. No es detección real de GPU. Un lease en el supervisor sólo modela intención: el host tendría que suministrar reloj monotónico, generación única duradera y comprobar ausencia efectiva del proceso y de launches pendientes. Una expiración reclama stop, no confirma stop. Sin recuperación duradera, no arrancar procesos tras reinicio. No es una autorización.

## Gates

- Windows: instalar y eliminar en usuario limitado; APIs de memoria/CPU/dispositivos, GPU CUDA y Arc/NPU, drivers, IDs estables, inventario de backends, proceso y árbol de procesos, autoarranque opcional.
- Optiplex: verificar host Proxmox y Debian LXC no privilegiado; systemd, cuotas CPU/RAM, caché y permisos, cgroups v2 incluso namespace parcial, sin root del host. No se entrega configuración de despliegue no aprobada.
- Medir CPU/AVX2/FMA, RAM, VRAM, temperatura/potencia/clocks si disponibles, almacenamiento, interfaces, versiones y microbenchmarks por equipo. Registrar capacidad teórica/detectada/validada separadamente; no presentar un dispositivo no observado como ausente.
- Probar inicio, lease/renew, cancelación, pérdida de host, parada y limpieza real, consumo idle y picos del árbol de procesos. F18a antes de F19. Ver D142–D150.

## F19b — RemoteRunner

`remote_runner::Runner` une el control existente, Supervisor, Mirror y Harness real, con una tarea por nodo. `sync_node` liga epoch provisional a peer/epoch control. Start exige sesión online, confirmación, mapeo de scope verificado, snapshot pin y reserva externa exacta, runtime/model/device local, offline/no secrets, herramientas read/search. Ready comprueba modelo efectivo y proceso aislado; model turn, usage, tool policy/approval/ticket/observe pasan por Harness real. Receipts correlacionados con Start y evidencia única; `advance` revalida sesión/lease/deadline, pérdida/quarantine y cancel retienen pin hasta cleanup. `finish` sólo retorna texto/hash de éxito de harness con autoridad viva y release físico atestiguado; nunca acredita head autoritativo ni claims semánticos, no exporta. Sin sockets, model invocation, OS isolation, sandbox, scheduler físico, persistencia o write/patch. Adaptador debe verificar identidad/mapping/reserva/medición, materializar snapshot, iniciar proceso y aplicar broker vivo; no usar con código no confiable. No se conectan nodos. Ver ADR-055 y evidencia.

Endurecimiento F19b: prepare_completion verifica resultado del Harness y autoridad/reserva activa antes de parada, conserva digest/proceso/evidencia/usage; finish exige cleanup de ese proceso y pin/reserva/efectos sin requerir reserva aún activa. Pérdida, vencimiento o cancelación invalidan completion incluso durante teardown; resultado tardío no acredita éxito. Artefactos de herramientas retienen hash de request/result, bytes y evidence, cap 8 MiB total. Tres pruebas adicionales escritas, no ejecutadas; host sigue responsable de verificar permiso vivo entre efectos, identidad, materialización, redacción y release físico.
