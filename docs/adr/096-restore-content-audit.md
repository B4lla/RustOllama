# ADR-096: Auditoría de supresiones de archivos y adjuntos antes de restaurar

**Estado:** diagnóstico offline de laboratorio. No habilita restauración ni
cambia la ruta actual de copias de fixtures (ADR-095). D243 y D244 permanecen
abiertas.

## Contrato

`lab-audit-restore-content <autoridad-actual> <candidato-aislado>` compara dos
directorios de instancia locales de confianza y previamente existentes. Usa
el UID del proceso obtenido del kernel y exige el mismo vínculo de propietario
y esquema actual en ambas bases. Cada lectura se hace en una transacción con
su lease de instancia, comprobación de integridad y reconocimiento del esquema.
El límite de 4096 filas conjuntas de referencias y adjuntos por base es estricto:
la fila adicional provoca un error, nunca se calcula un resultado sobre un prefijo.

Se comparan las referencias CAS con todos sus campos relevantes (identidad por
ámbito, namespace y objeto, fecha, huella/tamaño y pin si corresponde), los
registros de adjuntos con sus revocaciones independientes y el estado del ámbito.
Conservar el blob o su referencia CAS no invalida una revocación del adjunto.
El comando devuelve solo contadores:

| Resultado | Significado |
| --- | --- |
| `missing_suppressions` | La autoridad conserva una referencia/adjunto suprimido que no figura en el candidato. |
| `resurrected` | El candidato presenta como activo un elemento suprimido en la autoridad, incluso por cierre o retirada de su ámbito. |
| `changed` | La identidad existe en ambos, pero sus metadatos o el estado del ámbito no coinciden. |
| `candidate_only` / `authority_only_live` | Identidad extra o viva que falta; exige revisión, no fusión automática. |

Una discrepancia devuelve código no cero. La ruta no cambia registros, no lee los
blobs, no abre archivos de un workspace y no aplica tombstones automáticamente.
La apertura normal de SQLite puede usar WAL/SHM y crear el archivo de lease.
Usar solo bases de confianza; no pasar backups desconocidos. La igualdad no
demuestra linaje, autenticidad, exclusión de secretos, consistencia física del
CAS, cobertura de derivados/otros dominios ni una instantánea coordinada con
escritores ajenos al lease. El informe siempre devuelve `restore_authorized=false`.

## Cómo probar

```sh
cargo test --locked -p ai-persistence --test restore_content
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
cargo build --locked -p ai-daemon
```

La API y sus tests son portables. El diagnóstico CLI está habilitado únicamente
en Linux. Se conserva el bloqueo de exportar/restaurar datos reales mientras
falten cifrado autenticado, gestión de claves, inventario físico y reconciliación
con supresiones vigentes autenticadas.
