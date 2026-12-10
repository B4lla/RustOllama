# ADR — F08a: correlación y proyección offline de cambios

Estado: implementado parcialmente, sin aceptación. D61–D67 permanecen abiertas.

Se amplía ai-git-inspect sin dependencias ni procesos. Separar capturas staged/working, rechazar cobertura incompleta y duplicados, conservar identidad byte-exacta y binario como desconocido. Índice por etapas sin inventar blobs ausentes. El parser de hunks no acepta headers completos, binarios ni combined patches; el consumidor futuro aporta vinculación exacta por repo/path/revisión y una captura consistente. La proyección ordinal side-by-side no promete similitud. Caps son defensivos de laboratorio, no SLA.

No introducir ejecución Git, stage/commit/push/PR, worktree o acceso a credenciales hasta resolver los gates F01/F04/F05/F06. La coincidencia de status no sustituye hashes ni locks. No hay migración ni cambio de versión. Las 13 pruebas nuevas se dejan pendientes de ejecución.
