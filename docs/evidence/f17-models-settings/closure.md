# F17 marketplace de modelos y ajustes portables

D138/D140/D19. Model-store marketplace: catálogo inerte JSON v1, hash/TTL, filtros por modelo/quant/arquitectura/licencia/capacidades declaradas/tamaño/contexto, paginación ligada a owner/epoch/revisión, favoritos/tags locales por entrada exacta. Import no verifica publisher ni licencia, claims de vision/tools no son soporte. Refresh local explícito y acotado mediante Store::list/inspect; correlaciona blob/bytes/metadata con catálogo, distingue sin observar/disponible/manifiesto local/mismatch. No confunde manifiesto con blob verificado. verify_local explícito rehash del CAS; fit sólo para perfil de benchmark exacto, no por bytes de fichero. No descarga, GC, carga runtime, ni ranking semántico. Catálogo cache export sin marks; persistencia de marks/autoridad y store ownership tras integración F03. Verificación blob completa síncrona existente, scheduling/cancelación fina pendiente.

Portable settings: JSON v2 allowlist estricta, migración de formato preferences-v1, preview tipado de tema, idioma, densidad, motion, contraste, zoom fuente, line numbers, wrap y política compaction. Sin campos arbitrarios, secretos, cuentas, rutas, permisos ni comandos. No nuevos defaults operativos. Theme/language exporta valores efectivos explícitos, no inventa unset. Preview lee snapshot coherente de owner/ancestry/override, produce diff y fingerprint; apply consume preview, requiere confirmación exacta y UID autorizado, revalida en transacción SQLite y aplica ambos overrides atómicamente a un scope mediante queries existentes. Rechaza cualquier campo avanzado aún sin schema, sin aplicar parcialmente. No detecta ABA de valores ni sustituye auth OS/IPC; host debe autenticar UID y revisión real. No migración adicional para evitar colisión con PR #1. Schema avanzado, hot reload/restart, otros ajustes, perfiles, borrado confirmado, UI y conexiones pendientes. Rango de zoom 50–200 candidato, no límite de producto validado.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-model-store --test marketplace
cargo test --locked -p ai-persistence --test portable_settings
cargo clippy --locked -p ai-model-store -p ai-persistence --all-targets -- -D warnings
```
Siete pruebas nuevas escritas, no ejecutadas; sin cambio de migración, dependencias externas ni activación real. Reconciliar lib.rs/owner_preferences.rs con PR #1. F17 sigue abierto.
