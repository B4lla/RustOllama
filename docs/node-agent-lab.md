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

## F18/F19: recursos observados adicionales

`ai-node-agent resources` es un diagnóstico one-shot separado: Linux lee /proc/stat, /proc/net/dev, /proc/meminfo y cgroup v2 canónico. CPU total excluye guest duplicado; ratios cpu.max de ancestros y cpuset efectivo se conservan sin redondear a núcleos. memory.max y memory.high se distinguen, con headroom por ancestro. Fichero ausente invalida esa familia, no equivale a ilimitado. Compara membership/mountinfo antes/después, no proporciona snapshot atómico ni verifica ancestros ocultos. En Windows devuelve N/D para estos nuevos campos; D143 APIs Windows nativas siguen pendientes.

El cálculo puro headroom resta una reserva explícita del menor límite observado (incluido high conservador); no autoriza reserva. Delta de muestras con epoch y tiempo monotónico del host detecta resets, cambio de interfaz y regresión; la tasa de interfaz es agregada, no ancho de banda disponible ni tráfico de un job. No captura IPs, seriales, secretos ni inicia procesos/red. Sin muestreo residente, autoridad de epoch, persistencia, GPU/NPU, disco, temperatura o potencia. Mantener `reservable_bytes: null`.

```sh
cargo test --locked -p ai-node-agent --test resources
cargo run --locked -p ai-node-agent -- resources
```

10 pruebas Rust nuevas escritas, no ejecutadas; probar también cgroups reales del LXC no privilegiado y Windows.
