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

## Consumidor offline de caché en daemon Linux

Instance::marketplace_sidecar exige UID de kernel y owner exacto, directorio privado separado de estado, lease propio, fichero dedicado marketplace.sqlite3 y layout acotado. Init explícito con staging/publish sin sobrescritura; no tocar state.sqlite3. catalog_cache valida payload tipado, SHA y TTL original antes de put, generación CAS y no extender TTL de una adquisición con igual timestamp. Restaura catálogos modelos/conectores con confianza no verificada; marcas vigentes exactas opcionales, nunca restaura inventario instalado, conexión o permisos. Comandos init/import/search por features existentes, solo operador local; IDs de scope de conectores son contexto del catálogo inerte, no autenticación de conversación. No sincronización de red, UI ni validación manual. No nueva dependencia.

## Catálogo local cruzado y marcas

lab-search-library-catalog enlaza caché owner con biblioteca registrada y resolver OS, refresca inventario local bajo lock y cuota, revalida binding. Filtros de texto, arquitectura, quant, licencia, bytes/contexto, capacidades declaradas, favoritos, tags y local-only. lab-mark-model-catalog escribe favoritos/tags inertes por generación exacta de catálogo/marcas y digest de entrada, vencimiento explícito; no renueva TTL de catálogo. Scope owner de conectores comprobado contra caché. Pruebas negativas de extensión TTL/reemplazo con igual timestamp escritas, no ejecutadas. Sin UI/IPC, sincronización remota ni runtime.

## Fusión de resultados upstream revisados

catalog_cache::models::merge_reviewed y connectors::merge_registry conectan candidatos vivos revisados con caché persistente, verifican generación y conservan caducidad mínima. Tiempo de ensamblado diferenciado de observación remota. Caché previa expirada requiere reemplazo completo explícito. Registry retira versiones observadas sin revisión vigente, conserva registros no observados y curated, nunca restaura trust ni cambia cuentas. No red ni host productivo en este incremento; sin compilación/validación manual.

## Coordinador remoto desde el daemon

Feature marketplace-sync-lab reutiliza upstream_http y registry_http. QueryContext intersecta RemotePolicy con ajustes de seguridad efectivos, exige owner/cache y scope exactos, y no crea reglas. DNS y GET requieren Ask separado, plazo máximo cinco minutos, timeout de transporte, cancelación y reloj con bloqueo ante revocación/retroceso. model_query acepta prior exacto para ETag; registry_query devuelve sólo búsquedas completas. Los snapshots vivos se revisan por los contratos existentes antes de merge_reviewed/merge_registry. Host debe mantener fence autoritativo y verificar settings_revision en cada observación; no implementación IPC de Host ni sincronización automática. Prueba de reloj escrita, no ejecutada. Sin nuevas dependencias externas.
