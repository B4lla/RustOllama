# F17 — Marketplace y ajustes avanzados (laboratorio)

## Contratos disponibles

- `connectors`: catálogo inicial de etiquetas, instalación/actualización/rollback por manifiesto revisado, observación de conexión por cuenta, entorno y recurso, TTL, Off por defecto, exposición lazy, revisión de cambios y preflight. Una instancia representa una conversación; la instalación es metadata local al lab, no una descarga. `Health::Enabled` no implica autorización efectiva. El host suministra el conjunto de herramientas tras intersectar grants superiores; no se implementa todavía la resolución jerárquica ni la autenticación.
- `compatibility`: contexto de manifiesto, benchmark de perfil exacto, evidencia y límites de memoria independientes. `MeasuredFit` no es garantía de ejecución ni recomendación del clúster. No hay datos de hardware reales ni estimación a partir del tamaño del fichero.
- `PortablePreferences`: formato `preferences-v1` canónico con `theme` y `language` exclusivamente. La importación es un preview tipado, sin I/O ni aplicación a otra cuenta/scope.

## Integración futura

Resolver F03/F10/F12 primero. El host autentica el scope, revisa el manifiesto y observa la conexión real; después construye el snapshot F10 a partir de los descriptores seleccionados. Revalidar la exposición F17 con binding actual y reloj monotónico inmediatamente antes de invocar; verificar además handle F10, schema y argumentos canónicos, política F05, approval y límites. El manager no autoriza acciones ni inicia transporte. Debe invalidarse al perder conexión o cambiar grants. El host deberá coordinar estas comprobaciones atómicamente con despacho; el lab no garantiza carreras ni revocación de llamadas ya enviadas. No trasladar credenciales a workers. Revisar D133–D141 y las dependencias de F17a/F17b (PLAN §21.6).

## Pruebas

```sh
cargo test --locked -p ai-tool-broker --test connectors
cargo test --locked -p ai-model-store --test compatibility
cargo test --locked -p ai-persistence --test portable_preferences
cargo clippy --workspace --all-targets --locked -- -D warnings
```

17 tests escritos (12 + 3 + 2), no ejecutados por ausencia de Cargo. No se conectan cuentas, no se realizan llamadas de red, no se inicia MCP ni se modifica SQLite. El catálogo no está persistido, la UI, instalación real, rollback de paquetes, skills/extensiones y ajustes restantes están pendientes.

## Catálogo offline F17a

`marketplace_catalog` implementa JSON estricto, TTL, filtros, paginación y revisión de cambios de versión ligada al ConnectorManager. Ver `docs/evidence/f17-marketplace-catalog/closure.md`. No acredita instalación física ni proveedores conectados.

## Modelos y settings portables

`ai-model-store::marketplace` correlaciona catálogo y manifiestos locales; `ai-persistence::portable_settings` importa JSON v2/v1 con preview y aplica tema/idioma por transacción. Los campos avanzados no se aplican sin schema. Ver `docs/evidence/f17-models-settings/closure.md`.

## Persistencia y preferencias avanzadas

Caché reconstruible SQLite, restore offline sin prolongar TTL y favoritos/tags exactos. Adaptador de settings avanzado preparado con fragmento SQL pendiente de migración coordinada. Ver `docs/evidence/f17-settings-cache/closure.md`.

## Preferencias de ejecución

`portable_settings::execution` prepara parámetros locales y budgets contra baseline/ceilings admitidos, no ejecuta ni autoriza. Los nuevos campos requieren fragmento SQL coordinado. Ver `docs/evidence/f17-execution-settings/closure.md`.

## Perfiles nombrados y reset

`portable_settings::named_profiles` conserva perfiles versionados por owner, `portable_settings::reset` prepara retirada de overrides exactos con herencia. Ver `docs/evidence/f17-profiles-reset/closure.md`.

## Registry y artefactos

`registry_sync` prepara resultados por búsqueda y `registry_http` (opt-in) trae páginas con autorización DNS/GET; `connector_artifact` verifica y publica bytes locales sin ejecución. Ver `docs/evidence/f17-registry-artifacts/closure.md`.

## OAuth, descubrimiento y journal

`connector_oauth`, `mcp_discovery` e `installation_journal` desarrollan flujo PKCE, descubrimiento moderno y handoff de instalación. Sin conexión real ni activación automática. Ver `docs/evidence/f17-marketplace-connections/closure.md`.

## Transporte HTTPS OAuth/MCP

`connector_http` feature mcp-http-lab ejecuta únicamente token exchange y tools/list JSON bajo autorización explícita. Ver `docs/evidence/f17-mcp-http/closure.md`; sin invocación ni credenciales reales.

## Callback y renovación OAuth

`oauth-loopback-lab` recibe callback local de una sola vez; `connector_oauth` admite renovación rotatoria explícita mediante el POST existente. Ver `docs/evidence/f17-oauth-lifecycle/closure.md`.

## Respuestas SSE

`mcp_sse` procesa un POST tools/list moderno con respuesta SSE incremental y respuesta final exacta; sin reanudación. Ver `docs/evidence/f17-mcp-sse/closure.md`.

## Discovery OAuth

`oauth_discovery` y `connector_http::fetch_metadata` preparan y adquieren los dos documentos well-known sin enviar credenciales. Ver `docs/evidence/f17-oauth-discovery/closure.md`.

## Compatibilidad MCP 2025

`mcp_legacy` y `connector_http::fetch_legacy` implementan handshake y descubrimiento explícitos Streamable HTTP 2025, sin downgrade. Ver `docs/evidence/f17-mcp-legacy/closure.md`.

## Descarga de modelos

`ai-model-store::download` reanuda tramos persistidos y publica a CAS; `download-http-lab` trae rangos HTTPS autorizados. Ver `docs/evidence/f17-model-download/closure.md`.

## Inventario y limpieza

`ai-model-store::storage` contabiliza uso y prepara preview no destructivo. Ver `docs/evidence/f17-model-storage/closure.md`.

## Flujo integrado de preferencias portables (daemon offline Linux)

Los comandos `lab-export-settings`, `lab-preview-settings`, `lab-apply-settings`, `lab-preview-reset-settings` y `lab-apply-reset-settings` reutilizan Instance y UID real, sin nuevo servicio ni rutas de entrada arbitrarias. Importar JSON por stdin (16 KiB máximo), revisar diff y fingerprint; aplicar con mismo JSON y fingerprint mostrado. Reset selectivo hereda o deja unset, no borra datos ni credenciales. Schema avanzado pendiente, rechazo atómico si falta. Ver evidencia f17-profiles-reset y pruebas de proceso del daemon. No UI/IPC ni Windows activo.

## Perfiles nombrados desde el daemon

`lab-list-settings-profiles` y `lab-show-settings-profile` consultan perfiles por UID OS. `lab-preview-save-settings-profile` / `lab-save-settings-profile` reciben JSON portable por stdin, revisión 0 crea; revisión actual actualiza. `lab-preview-delete-settings-profile` / `lab-delete-settings-profile` retiran el ID sin cambiar preferencias activas. `lab-preview-apply-settings-profile` / `lab-apply-settings-profile` aplican un perfil a un scope concreto con fingerprint de la operación exterior. `lab-show-effective-settings` presenta valores efectivos y ámbito de origen, incluso si no hay preferencias guardadas. Los perfiles requieren la migración coordinada y fallan cerrados sin ella. Sin activación runtime/IPC/UI ni Windows.

## CLI de biblioteca privada de modelos

`model-store-probe installed`, `verify-installed`, `versions`, `catalog` (snapshot JSON por stdin con SHA y TTL originales), `preview-version` y `apply-version` consumen los módulos F17 existentes. Filtros de catálogo con comparación CAS local, resultados JSON, ausencia de compatibilidad medida explícita. Preview/apply de create/update/adopt/rollback/retire conserva historial y exige fingerprint exacto e instante de emisión; el reloj se obtiene del sistema y la aplicación revalida TTL. No modifica runtime ni borra blobs. `--help` documenta argumentos. Es un laboratorio de operador local con CAS privado, no una autenticación del daemon por hashes ni descarga real. El binding del host y la integración UI/IPC siguen pendientes.

## CLI del marketplace de conectores

`cargo run --locked -p ai-tool-broker --bin connector-marketplace -- initial` presenta los cinco conectores iniciales como etiquetas pendientes de configuración. `catalog OWNER WORKSPACE PROJECT|- CONVERSATION SHA256 FETCHED_MS EXPIRES_MS [filters]` lee snapshot JSON por stdin, conserva TTL, trust unverified, salida JSON. `cargo run --locked -p ai-tool-broker --features registry-http-lab --bin connector-marketplace -- registry OWNER WORKSPACE PROJECT|- CONVERSATION SEARCH` consulta el Registry oficial con el adaptador HTTPS existente, consentimiento interactivo exacto por DNS y GET, resolución conservadora y límites. No persistencia de instalación, OAuth ni ejecución; scope declarado por operador, no auth OS. No se realizó consulta real durante el desarrollo.

## Configuración por conector y cuenta

`ConnectorManager::selection_snapshot`, `preview_selection` y `apply_selection` ofrecen a un host autenticado lectura de cuenta/herramientas Off y cambios atómicos revisados, incluyendo desactivar todas. Revalidan schema, binding, revisión, política Ask y grants vivos; ningún cambio de exposición autoriza invocación. `disable_account_exposure` invalida la observación local, separado de revocación OAuth/vault. Sin IPC/UI ni persistencia de grants nuevos.

## MCP manual y journal de instalación remoto

Registrar `marketplace_catalog::custom::Draft` mediante preview/apply Ask; entrada `custom-ID`, versión y endpoint exactos, sin confianza de publisher ni permisos. Revisión aparte para instalación. `installation_journal::Plan::authorize_commit` y `Catalog::apply_committed_remote` conectan revisión/receipt con la proyección de install/update/rollback/remove y retirada de exposures. El host debe persistir atómicamente primero (PR #1), autenticar scope y reconciliar ante fallo; sin UI ni ejecución.

## Controles offline de descargas

`model-store-probe downloads ROOT OWNER_HASH LIBRARY_HASH MAX_JOBS MAX_ITEMS` muestra inventario, progreso y readiness. `preview-pause` / `apply-pause` y `preview-recovery` / `apply-recovery` usan revisión exacta de 60 s con nonce explícito y fingerprint. `quota` muestra admisión lógica, sin prometer reserva de volumen compartido. Ver `--help`. La pausa no interrumpe writer activo ni concede reanudación; requiere lock libre. No ejecuta descarga ni borra blobs.

## Consultas públicas de modelos

`cargo run --locked -p ai-model-store --features download-http-lab --bin model-store-probe -- hf-search OWNER WORKSPACE - CONVERSATION QUERY` consulta Hugging Face; `hf-revision OWNER WORKSPACE - CONVERSATION REPO COMMIT_SHA` consulta artefactos de revisión fija; `ollama-manifest OWNER WORKSPACE - CONVERSATION NAMESPACE MODEL TAG` consulta el Registry Ollama. Terminal interactiva obligatoria y revisión por efecto DNS/GET; salida JSON de metadatos acotados, sin credenciales ni descarga. Consulta pública únicamente, sin soporte para repos privados o autenticación registry.

## Adquisición de un artefacto público por pasos

`model-store-probe acquire ROOT CONFIG_JSON` (feature download-http-lab; terminal interactiva) usa la configuración documentada en `--help`. Ejemplo de query: `{\"HfRevision\":{\"repo\":\"publisher/model\",\"revision\":\"<commit SHA-1 completo>\"}}` o `{\"OllamaManifest\":{\"namespace\":\"library\",\"model\":\"model\",\"tag\":\"tag\"}}`. Requiere evidencia independiente, licencia, artefacto exacto, límites de cuota y allowlist de dominios explícitos. Repite con misma configuración para avanzar hasta max_ranges por sesión; `publish:true` requiere aprobación separada al completar. No soporta auth privada, Xet nativo ni resume automático de estado incierto. No se ejecutó ni validó en este incremento.

## Preparación de cambio de almacenamiento

`model-store-probe copy-library SOURCE DEST OWNER_HASH LIBRARY_HASH MAX_ITEMS MAX_BYTES MIN_FREE_BYTES NONCE_SHA` revisa y copia una biblioteca privada a destino vacío/subconjunto exacto, bajo ambos locks, preservando manifests y tags. Terminal interactiva; origen intacto, ningún cambio de binding. Requiere consumidores externos quiescentes, no staging/descargas activos ni ledger GC; se permite nueva revisión de copia parcial tras fallo. El cambio efectivo de ubicación requiere autoridad host/PR #1.

## Requisitos de hardware y compatibilidad

`model-store-probe hardware-fit ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS MANIFEST_SHA CONFIG_JSON` compara modelo local rehashado con perfiles de hasta 32 equipos. JSON estricto con `context_tokens`, `devices`, cada uno con `id`, `runtime_sha256`, `capacity` y `measurement` opcionales (ver --help). Requisitos y faltantes de RAM host/device sólo a partir de evidencia exacta aportada por operador, sin sumar pools compartidos. No mide ni detecta hardware, no reserva recursos, no recomienda cargar automáticamente.

## Orquestación OAuth y descubrimiento

Módulo connector_session bajo features mcp-http-lab + oauth-loopback-lab: connect, discover y publish enlazan flujo OAuth PKCE y custodia Book con transporte tools/list, revisión de schemas y modos Off. Host proporciona consentimiento real, UI privada para browser, política/clock/fence y cancelación; ninguna credencial devuelta al usuario/agent, ninguna ejecución automática. Metadata verificada y registro de cliente siguen siendo requisitos; journal de credenciales, persistencia, revocación y host productivo pendientes.

connector_session::refresh y disconnect consumen custodia viva; rotación y revocación requieren aprobación separada por efecto y no se reintentan si son inciertas. El resultado distingue logout local y respuestas RFC7009 por token. Login preflight y fence de exchange incierto impiden reusar epoch. Vault estacionado, journal durable y UI pendientes.

## Ajustes operativos offline Linux

`lab-preview-setting DIR SCOPE ID FIELD VALUE` y `lab-apply-setting DIR SCOPE ID FIELD VALUE FINGERPRINT` editan individualmente campos allowlisted, con impacto y diff heredado. `lab-preview-execution-settings` resuelve perfil efectivo y proyecta runtime/budget/contexto a partir de baseline y techos explícitos (ver --help); no arranca runtime. `lab-show-maintenance-policy DIR` y `lab-list-model-libraries DIR` muestran política owner y bindings opacos; no activan servicios ni cambian almacenamiento. Schema avanzado coordinado requerido para esas operaciones. Sin nueva dependencia.

## Preferencias restrictivas de herramientas

`ai_daemon::operational_policy::Settings` (feature credential-marketplace) aplica restricciones al Policy vigente y al RemotePolicy ya configurado; no concede permisos. Terminal `execute_reviewed` exige límites host, aprobación exacta y scope. `RemotePolicy::narrow` no amplía allowlist o presupuesto. Git local continúa sujeto al adapter real y política no-auto-push. Host debe re-resolver autoridad antes de cada efecto; sin UI, persistencia de settings ni transporte nuevo.

## Restricciones persistentes y revisión de reclamación

`lab-show-safety-settings DIR`, `lab-preview-safety-settings DIR REV MASK TERMINAL_MS TERMINAL_BYTES REDIRECTS WIRE_BYTES DECODED_BYTES` y `lab-apply-safety-settings` con fingerprint. Máscara write=1, execute=2, git=4, network=8, credential=16, delete=32, install=64; bit activo sólo permite Ask cuando autoridad vigente lo admite. Schema coordinado requerido. `model-store-probe reclaim-preview ROOT OWNER_HASH LIBRARY_HASH MAX_ITEMS manifest:SHA256 [orphan:SHA256...]` muestra bloqueos y bytes lógicos, siempre cobertura incompleta y sin autorización de eliminación. Ningún efecto destructivo.

## Biblioteca vinculada al daemon

Feature `model-marketplace` de ai-daemon: `model_marketplace::Host` es contrato in-process para resolver binding estable/privado y mantener fence; `open`, `inventory`, `assess`, `verify_preferred`, `preview_policy` y `PolicyReview::apply` enlazan persistencia owner y CAS establecido. No se crea layout ni se deriva path de hash. No habilita biblioteca fuera de cuota. Pendiente implementación host OS, migración #1, reservas/runtime/IPC y regenerar Cargo.lock coordinadamente. No compilado.

## Observación Linux de bibliotecas registradas

Con feature model-marketplace, `ai-daemon lab-probe-library-binding DIR OWNER LIBRARY_SHA CAS_ROOT FILESYSTEM_UUID` obtiene binding candidato de dispositivo de bloques y directorio privado establecido, sin registrarlo. `lab-inspect-model-library` usa los mismos argumentos para inventario; `lab-assess-model-library` añade bytes de reserva/staging; `lab-verify-preferred-library` añade scope-kind/id. Los últimos tres requieren binding persistido exacto habilitado. UUID root-managed, st_dev/rdev y ruta/inode comprobados; no adopta bindings anteriores. No soporte universal de FS, reserva física, runtime, quiescencia ni traslado. Schema y registro autoritativo pendientes.

## Caché offline de marketplace (Linux)

Con features model-marketplace y/o credential-marketplace, `lab-init-marketplace-cache DIR OWNER CACHE_DIR --confirm` prepara SQLite separada en directorio privado existente sin solapar estado. `lab-import-model-catalog DIR OWNER CACHE_DIR GENERATION SHA FETCHED_MS EXPIRES_MS --confirm` lee JSON tipado por stdin; `lab-search-model-catalog DIR OWNER CACHE_DIR QUERY` consulta el snapshot. Para conectores los comandos `lab-import-connector-catalog` y `lab-search-connector-catalog` añaden WORKSPACE PROJECT|- CONVERSATION antes de generación/query. Scope declarado es contexto de catálogo inerte, no grant. No renovar TTL al restaurar, no reinstalar, no inferir conexión, no escribir state.sqlite3. Cache reconstruible y no backup autoritativo.

`lab-search-library-catalog DIR OWNER CACHE_DIR LIBRARY_SHA CAS_ROOT UUID QUERY [filters]` cruza inventario estructural bajo lock (no rehash de blobs); `lab-search-model-catalog` admite filtros salvo local-only. `lab-mark-model-catalog` exige generación/hash de catálogo, generación marcas, clave/digest exactos, TTL y confirmación; muestra nueva generación, no cambia TTL remoto. Ver --help.

`marketplace-sync-lab` (Linux) conecta las consultas públicas mediante catalog_sync::QueryContext, model_query y registry_query con Effective y RemotePolicy vigentes. Requiere Host autenticado, consentimiento exacto DNS/GET, cancelación y fence de autoridad. No habilita red, instala o descarga automáticamente. Publicación de resultados mediante revisión separada y merge de caché. Sin ejecución de red ni compilación.

`connector-marketplace initial` muestra perfiles iniciales con endpoints documentados, requisitos y bloqueos. `initial-draft ID` exporta propuesta Entry sin confianza; instalación y OAuth siguen requiriendo autoridad y revisión. Supabase no debe conectarse sin el scoping requerido. Sin conexión real.

`connector_session::discover_oauth_metadata` consume el binding instalado y selección de issuer/client/scopes del host, obtiene resource/issuer mediante tres Ask por documento y entrega Metadata para review PKCE independiente. Requiere features mcp-http-lab + oauth-loopback-lab; sin cliente preexistente admitido, no hay login. No activa red ni ejecuta comandos por sí mismo.
