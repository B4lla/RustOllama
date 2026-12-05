# ADR-009 — Inspección Git aislada mediante capturas

Estado: provisional; F08 de producto bloqueada por F04 y F06 no aceptadas.

## Decisión

El plan §2 recomienda Git CLI con argumentos seguros. Antes de conectarla a un ejecutor, `ai-git-inspect` implementa un consumidor puro de tres formatos NUL de la CLI: status porcelain v2 con `--branch`, diff `--name-status` y `--numstat`. No se añade dependencia externa ni acceso a red, repo, config, credenciales o procesos. El binario sólo acepta bytes por stdin con opt-in para mostrar el resultado. La captura debe proceder de una operación Git exitosa, completa y autorizada; el parser no puede establecerlo por sí mismo.

La representación separa HEAD inicial/detached, tracking local y conteos ausentes, cambios staged/unstaged, conflictos, rutas originales/actuales, submódulos, scores y estadísticas binarias. Los paths son bytes opacos; no se convierten en targets del filesystem. Se ignoran cabeceras futuras de status y se rechazan registros desconocidos, tamaños excesivos y framing inválido. Se admiten OID SHA-1/SHA-256 sintácticos sin afirmar soporte real de repos SHA-256. Los caps de 1 MiB y 16.384 registros son provisionales para laboratorio. Una captura válida no prueba frescura, integridad semántica, identidad de repo o autorización; tampoco prueba que los comandos separados describan el mismo snapshot.

Las pruebas tienen nueve capturas generadas por Git real en un repositorio efímero, sin remoto, y casos negativos sintéticos. Se ejercita comparación por merge-base con ramas divergentes, pero no se implementa resolución de base en Rust. Python es exclusivamente un script de validación de fixtures, no requisito de runtime.

## Alternativas y gate

No reutilizar el ejecutor F05 para ejecutar Git arbitrariamente: Git puede activar filtros, fsmonitor, hooks, helpers, config, submódulos y otros procesos, incluso con comandos aparentemente de lectura. La política y el sandbox F05 siguen abiertos. No se fija todavía selección de binario, versiones soportadas, API de revisión, semántica de worktree, autoridad para commits ni PR. No se implementan mutaciones, patch/hunks, watcher, fetch, push ni autenticación. No se añade un broker Git paralelo.

Para integrar: cerrar F04/F06 y controles pertinentes de F05/F01; validar parser y capturas reales en Windows/Linux; diseñar ejecutor tipado con identidad de repo, límites, cancelación, sandbox, revisión y config segura; integrar snapshots, worktrees y política de mutación. Ver D61–D67. Ninguna fase queda cerrada con este incremento.
