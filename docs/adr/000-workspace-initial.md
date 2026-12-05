# ADR-000 — Workspace inicial de contratos

Estado: provisional, pendiente de validación. Decisión técnica del incremento, no requisito de producto inferido.

El primer incremento usa Rust 1.85.1/edition 2024, crates de biblioteca pequeños con dependencias exclusivamente locales y CLI de diagnóstico. Se utiliza LTO thin en release como candidato del §13; no se afirma beneficio medido. No se ha impuesto un framework de UI, un runtime, SQLite, Tokio o un protocolo wire antes de sus consumidores y spikes. No se han creado carpetas o bins vacíos para aparentar avance.

IDs: ASCII alfanumérico con guion/guion bajo, no vacíos y máximo provisional 128 bytes; son identificadores opacos, no tokens de autenticación. Tiempo Unix en milisegundos, secuencia desde 1 por run/owner. Versiones mayor/menor: negociación conservadora del menor minor en el mismo major, que exige mantener compatibilidad explícita. El cursor rechaza gaps, replay, stream distinto y overflow; no sustituye autenticación ni garantiza exactamente una vez en almacenamiento. Se revisarán estos detalles en F00/F01 cuando existan serialización y persistencia.

Toolchain elegida como base conocida que soporta edición 2024, no como última versión ni decisión definitiva; validar con candidatos de UI. El lockfile fue escrito manualmente para grafo local mínimo porque Cargo no está disponible. Antes de declarar reproducibilidad, ejecutar Cargo y corregir si procede.
