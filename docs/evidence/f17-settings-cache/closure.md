# F17 — persistencia reconstruible de marketplace y ajustes avanzados

D133/D138/D140/D19. Cache SQLite dedicada opt-in, tres categorías fijas, propietario opaco, hash de payload, generación CAS optimista, TTL original y límites. No abrir state.sqlite3 ni guardar instalaciones, sesiones, confianza, credenciales o grants. Host debe proporcionar conexión privada y validar payload tipado, ACL, cuotas físicas y ubicación. Es caché reconstruible: no es backup autoritativo. Restore offline de ambos catálogos conserva vencimiento incluso expirado y no restaura confianza de conectores. Modelo: export/import de favoritos y tags exactos owner/entry digest, descarta marcas obsoletas, nunca restaura inventario local. Host coordina guardar/cargar blobs y UI; no se hace sincronización de red ni persiste instalación efectiva.

Ajustes avanzados: fragmento SQL sin numerar advanced_preferences.sql, owner/ámbito/clave con tipos y triggers de scope vivo. No añadir a migraciones automáticamente para evitar colisión con PR #1 (schema principal avanzado allí). Adaptador lee presencia de tabla y triggers, resuelve valores efectivos y overrides por ámbito, incluye diff y fingerprint en el preview existente, escritura mixta con tema/idioma en la misma transacción, export tipado. Sin fragmento integrado, bloquea aplicación avanzada completa; no se simula éxito ni se crea tabla ad hoc. El fixture unitario instala sólo en DB temporal. Integrar número definitivo, migración/restore/backup/integrity/guards y validar esquema tras PR #1 antes de activar. Persistir compaction no ejecuta compactación; aún falta consumo por runtime/UI. No introducir ajustes de credenciales, seguridad, recursos o borrado por import portable.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-persistence --test marketplace_cache
cargo test --locked -p ai-persistence --lib advanced_tests
cargo test --locked -p ai-persistence --test portable_settings
cargo test --locked -p ai-model-store --test marketplace
cargo test --locked -p ai-tool-broker --test marketplace_catalog
```
Cinco pruebas nuevas escritas, no ejecutadas; sin cambio de migración numerada ni deps. Quedan integración de caché en host, instalación autoritativa, firmas/Registry/OAuth/MCP, schema final de settings, reload, más categorías y UI.
