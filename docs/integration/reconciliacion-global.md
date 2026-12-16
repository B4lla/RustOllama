# Reconciliación global de RustOllama

Fecha de inicio: 2026-12-16. Objetivo explícito del propietario: **fusionar todas las ramas de desarrollo útiles en develop, interconectar todo el código ya desarrollado y dejar un inventario único de funcionalidades pendientes**. No equivale a declarar el producto terminado. PLAN.md conserva autoridad sobre alcance y requisitos.

## Reglas y criterio de cierre

- Reutilizar servicios y contratos existentes; no crear otro launcher, broker, registro de cuentas, esquema o backend para resolver un conflicto.
- PR #30 es el núcleo de integración; #31 es consumidor UI compartido GPUI/Floem; #32 integra proveedores/adjuntos, no debe convertirse en un segundo workbench.
- Comparar ancestro, destino y origen por blob y modo; conservar cambios exclusivos, revisar divergencias semánticas, eliminaciones y renombres, registrar origen y decisión. No usar ours/theirs de forma masiva ni marcar una rama integrada por incorporar algunos archivos.
- Mantener F01 como persistencia y autoridad lógica, F18 como credenciales/revocación; identidad, aprobación y autorización independientes. No habilitar rutas no conectadas ni fallback de cuenta. Windows y Linux deben quedar explícitamente diferenciados.
- No ejecutar builds, pruebas, validadores ni CI manual en esta etapa de desarrollo, por instrucción del propietario. Mantener validación y aceptación separadas; no afirmar que una revisión compila o funciona físicamente. No saltarse gates de merge protegidos. No modificar main.
- Antes del merge final: reconciliar Cargo.lock, features, exports, migraciones y SHA256SUMS; evitar números SQL reutilizados o reescritura de migraciones ya aplicadas sin procedimiento compatible. Conservar un único esquema y registrar adaptación de bases existentes. Si se consolida baseline preproducción, hacerlo en incremento específico con actualización de BD existente y revisión de seguridad.
- Fusionar ramas de integración y áreas originales únicamente después de verificar cobertura del código útil y registrar exclusiones justificadas. Conservar ramas con trabajo exclusivo; no eliminar ramas ni worktrees con cambios no publicados. Revisar ramas remotas/locales y worktrees .tmp al cierre; limpieza solo tras integración o conservación explícita. No cerrar PR por mera coincidencia de títulos.

## Fase R0 — inventario y base fijada

Revisiones observadas:
- #30 integration/product-f24-f20: 732de9bd0ade5ca86e0eee704d9df941a84cfbfd
- #31 integration/native-ui-product: c778120bf8160467f759f39ef50890174c5f2654; ancestro común f97f288e90da89128129fed7e5fde8c3098c6782.
- #32 integration/provider-attachment-dispatch: 8f168d4210a62170f110b472af288e9565eb54ab; ancestro común cd1d12a9be81b969448b278a72f2d1f691463958.

Árboles completos recursivos, no truncados, comparados por blob/modo incluyendo altas y bajas. Los conteos de cambios son relativos al ancestro de cada par, no cantidad de conflictos textuales:

| Origen hacia #30 | Cambios iguales | Solo origen | Solo núcleo | Divergentes |
|---|---:|---:|---:|---:|
| #31 | 3 | 47 | 574 | 31 |
| #32 | 46 | 70 | 177 | 42 |

Las estadísticas de comparación REST limitadas a 300 archivos no son suficientes para justificar un merge. Repetir inventario con los heads vigentes antes de cada bloque.

## Secuencia de reconciliación

| Bloque | PR | Entregable / gate de integración | Estado |
|---|---|---|---|
| R0 | Todas | Inventario, autoridad, registro de decisiones y pendientes | Iniciado |
| R1 | #30/#32/#11/#1/#18 | Registro de cuentas Codex: importar finalización asíncrona compatible, conectar revisión del registro y broker, confirmación y reconciliación sin replay | En curso |
| R2 | #30/#24/#32/#31 | Claude: conservar controlador Windows compartido de #30, comparar servicio #24, ACL/fence/journal, identidad, selección, autenticación sin workspace y ejecución con workspace | Pendiente |
| R3 | #30/#31/#32 | Reconciliar contratos IPC y UI, catálogos, historial/preferencias, terminal nativa y acciones revisadas. Un solo consumidor por capacidad, conservar avances Windows | Pendiente |
| R4 | #11/#24/#18/#1/#32 | Cerrar launcher/supervisor, login/logout real, cambio de cuenta, expiración, modelo/razonamiento, uso y contexto, adjuntos, envío, streaming, persistencia, recuperación y cancelación | Pendiente |
| R5 | #13/#23 | Herramientas, MCP físico, aprobación, catálogos, OAuth/conectores, descargas y marketplace conectados a broker y UI | Pendiente |
| R6 | #5/#14/#29 | Scheduler/CAS, workspace y sincronización, transporte relay/mTLS, autoridad de nodos, recuperación y notificaciones | En curso |
| R7 | #25/#27 | Optimización, KV/especulativa/MoE, Intel Arc/NPU, fallback autorizado, integración hardware y métricas | Pendiente |
| R8 | #3/#1 y todas | Reconciliar remanentes originales y ramas cerradas/no fusionadas, persistencia y backups, interfaz, dependencias, esquema, documentación. Consolidar en develop sin perder cambios | Pendiente |
| R9 | Todas | Inventario final de funcionalidades, validación separada, aceptación y limpieza segura | Pendiente |

PR abiertas identificadas: #1, #3, #5, #11, #13, #14, #18, #23, #24, #25, #27, #29, #30, #31, #32. No asumir que una PR cerrada o una rama sin PR carece de código exclusivo: auditar también esas ramas antes de cierre.

## R1.1 — recuperar el contrato asíncrono de onboarding Codex

Archivo: `crates/provider-gateway/src/lifecycle/process/onboarding.rs`.
- Origen #32 fijado: 8f168d4210a62170f110b472af288e9565eb54ab; blob c2be76899dba975afedc69e8853727d5df3e31b4.
- Núcleo y ancestro comparten blob 983ec6b1c8c7aa4e7e4b757a1d78b95344730bd7; no existe divergencia en este archivo.
- Se importa el blob exacto, sin reimplementar el flujo. Conserva finish síncrono como wrapper y añade finish_async para registro durable con I/O, timeout y revalidación de claim/autoridad/expiración antes de publicar; conserva reconciliación tras incertidumbre.
- Rust 1.85.1, edición 2024 y Tokio time ya figuran en el núcleo. Sin dependencias nuevas. No se ha compilado ni ejecutado el proveedor.
- **No cierra el login:** falta conectar canonical_onboarding, codex_accounts, native_registration, broker y consumidores, comparando especialmente canonical_auth y provider_auth_launcher divergentes. No sustituir interfaces de producto en bloque ni activar efectos.

## Funcionalidades pendientes (inventario de trabajo, no lista exhaustiva de requisitos)

Actualizar este inventario al terminar cada bloque y enlazar los detalles existentes en PENDIENTE.md, PLAN.md y DECISIONES_PENDIENTES.md; diferenciar código integrado, desarrollo residual, validación y hardware/servicios externos.
- Persistencia/seguridad: backups y restore de producto, identidad local Windows, autoridad remota, custodia nativa, revocación física, recuperación y migraciones compatibles.
- Proveedores: alta real independiente, login/logout, perfiles y cuentas múltiples, selección de cuenta/modelo/razonamiento, cuotas/tokens reales, contexto y compactación, adjuntos binarios, conversación/turno, streaming, persistencia, herramientas/archivos/subagentes y recuperación de ejecución.
- UI: comandos de mutación autenticados, preferencias, historial y catálogo, terminal/editor/Git, chat, notificaciones, selección de toolkit y aceptación nativa.
- Herramientas/marketplace: permisos persistentes, MCP real, cancelación física, resultados revisados, OAuth/credenciales, catálogos remotos, descarga/instalación.
- Scheduler/CAS/sync: autoridad efectiva, transferencia, observación, recovery durable sin replay, trabajos automáticos, reservas, múltiples nodos, mTLS y PKI.
- Inferencia y optimización: modelos reales, hardware Intel/NVIDIA/CPU, runtime, scheduler/subagentes, KV, MoE, especulativa, mediciones reproducibles.
- Otros módulos: navegador, skills, contexto/memoria, testing y workspace; contrastar cada capacidad con PLAN.md y cada rama pendiente.
- Validación separada: lockfiles, checksums, formato, Clippy, build, pruebas, CI y aceptación física; no hay evidencia de esta revisión.

## Registro de cambios

| Incremento | Alcance | Resultado |
|---|---|---|
| R0/R1.1 | Inventario completo de #30/#31/#32 y recuperación del contrato de onboarding | Preparado para integración en el núcleo; sin merge de ramas completas ni ejecución de validadores |

## R1.2 — conexión del registro asíncrono al producto

- Fuente #32: canonical_onboarding, provider_auth_intents, codex_accounts (stage) y native_registration. #30 contiene una evolución diferente de Registry/RegistryHost, revisión de cuentas, recuperación, lanzamiento y StopRegistry; se conservan esas autoridades.
- Login y Endpoint comparten finish_native_async/execute_async; entradas síncronas anteriores son adaptadores. El launcher productivo usa el callback asíncrono: verifica propietario/scope F01, ausencia de epoch 1, broker F18 exacto, estado físico y plazo antes y después de registrar. Conserva doble readback del recibo durable y revisión independiente, sin importar otro módulo de cuentas que replique estas responsabilidades.
- El endpoint consume la intención una sola vez y acota el timeout restante. La publicación productiva verifica vista Ready, identidad, generación, perfil, release, política y schema del recibo persistido antes de escribir en F01. Un fallo/cancelación de la escritura mantiene Reconcile y no expone un epoch como publicado.
- No se cambia el journal ni el esquema; no se habilita login automático ni se afirma autenticación física. Las operaciones de FS síncronas conservan los límites originales; timeout cooperativo no equivale a cancelación física.
- Detectado hash previo desactualizado en provider_auth_launcher.rs; contenido confirmado con lectura directa del blob. Recalcular exclusivamente entradas de archivos modificados; no certificar el manifiesto completo.
- Pendiente R1.3: revisar gates F18/identidad alrededor de publicación F01 (post-write y recuperación), contrastar catálogo/revocación/logout de codex_accounts con canonical_auth y conectar consumidores exclusivos sin duplicar; reconciliar restantes divergencias #11/#32. Build, pruebas y aceptación no ejecutados.

## R1.3 — publicación y recuperación canónica de cuentas

- Se reutiliza review_codex_view_epoch, extraído de review_codex_epoch, para comprobar el epoch vigente, proof nativo, suscripción y revocación tras la escritura F01. Sin nuevo registro.
- El endpoint consume la misma intención autenticada; la publicación productiva exige el broker original, vista/recibo durable, plazo de la intención y de la selección y revisión física antes y después de SQL. El estado permanece Reconcile hasta completar el readback; si falla una publicación aprobada, el launcher solicita suspensión registrada. La API lab se conserva separada.
- Recuperación Ready distingue cuenta ausente de epoch 1 ya publicado: el segundo caso solo verifica el registro existente, sin volver a crear una cuenta. El recorrido recover_account vuelve a comprobar reloj, selección, journal y broker con muestras frescas. El helper histórico recover_ready recibe una muestra fija: no sustituye al recorrido completo con reloj.
- Regresión escrita del límite temporal; no ejecutada. La incertidumbre de cancelación física, suspensiones que fallen, autoridad de despliegue y recuperación de extremo a extremo siguen pendientes. No se afirma que la publicación esté atómica entre F01 y F18.
- Pendiente R1.4: reconciliar catálogo y selección de cuentas; comparar revocación/logout con #32/#11, evitando duplicar canonical_auth y el supervisor. Revisar también consumidores de Windows y bloqueo de admisión tras publicación incierta.

## R1.4 / R1.5 — inventario de cuenta, selección y logout

- Comparado codex_selection.rs #30/#32: blob idéntico 47660167cd309d048faa9fc54772c06c9cda4ab4. El núcleo ya contiene selección inicial y cambio explícito anclados (product_credentials/codex_runtime.rs); no se importa otra implementación.
- Recuperada la proyección de estado de codex_accounts de #32 en canonical_auth, vinculada a inspect_codex_account_anchored del producto: F01 epoch vigente, prueba nativa de identidad, journal publicado, recibo y F18 exacto. ReadyProfile es metadato local, nunca login/entitlement ni autorización; los desacuerdos se distinguen de Unavailable y de los tombstones. El inventario IPC existente sigue siendo metadata, no se etiqueta como login; queda pendiente conectar vista enriquecida a consumidor de producto y UI.
- Selección y cambio de cuenta revalidan el proof F01 nativo y el broker antes de modificar Book/journal, además de los controles existentes de sesión, revisión y worker. No cambia la selección automática ni se transfiere contexto.
- Revocación: se conserva canonical_auth::revoke_codex_with_broker, que intenta ambas fences tras F01 y entrega stops registrados incluso ante errores. No se importa revoke_idle de #32 como flujo paralelo. Logout reutiliza el executor físico existente, con correlación de cuenta F18, plazo antes de efecto y readback posterior de tombstone, generación y broker. Suspensión/retirada física todavía depende del supervisor y host independiente; no se afirma logout comprobado en un proveedor real.
- SHA256SUMS: regenerar entradas tocadas, incluida la anteriormente ausente de codex_selection.rs; no certificar el resto.
- Pendiente: contrastar remanentes #11/#18, consumidor de catálogo y login sin workspace, compilar y validar contratos; no se han ejecutado validadores.

## R1.6a — consumidores del catálogo e inventario de remanentes

- UI compartida GPUI/Floem: recuperar de #32 la consulta CurrentAccounts ya disponible tanto en el servidor Linux como Windows. Una fila por ID vigente (incluidas revocadas), cursor por ID, no por epoch histórico; conservar la consulta exacta por ID/epoch de #30. No cambiar el protocolo ni añadir otro socket. Las pruebas fuente se adaptan a IDs únicos; no se ejecutan.
- El comando foreground codex-account-check reutiliza ProductCredentials y el journal anclado, lease offline, confirmación de arranque y suspensión al salir. Consulta el estado enriquecido R1.4 para un epoch 1 exacto, sin habilitar el broker, sin crear una cuenta ni abrir sesión. En modo suspendido puede informar Unavailable incluso con perfil local correcto. No afirma login. No abrir el journal desde el handler IPC cancelable: la inspección de broker puede verificar autoridad y solicitar stops. Pendiente proyección acotada y publicada por propietario de runtime para enriquecer UI; el IPC actual solo devuelve metadatos F01.
- Inventario completo de blobs/modos con #30 fijado en addd3c152e765a2b85f669d2622095499a9fdefd (cada par contra su ancestro común, no conflictos textuales):
  - #11 7393cc7ec42ecc6ded4f5cb8a533bc15403c17c2: 11 iguales, 65 solo origen, 1304 solo núcleo, 78 divergentes. Revisar account_registry/protected_anchor, OAuth policy/enrollment/Windows identity, runner/supervisor, chat_stream/projection, driver/intents y SQL 0045_windows_provider_owner (no importar número en conflicto).
  - #18 b1b80a3526e1bbb38e42a7f0bae05a0dd7f08e53: 7 iguales, 13 solo origen, 1360 solo núcleo, 26 divergentes. Revisar contained_git, local_process linux_tree/windows_tree, gates/verificadores, supervisor/credential recovery; reservar Git para R5/R6 si no afecta a la identidad.
  - #32 8f168d4210a62170f110b472af288e9565eb54ab: 46 iguales, 67 solo origen, 178 solo núcleo, 45 divergentes. Conservar exact lookup de #30 y contratos Windows; canonical_provider solo difiere en formato según comparación de líneas, no importar a ciegas; revisar auth IPC/visores, provider_metadata, runtime_host y remanentes de servicios de UI.
- Ancestros #11/#18 3fb62ebbf241f3e8fe43a975ef37ebb1190c0dec, #32 cd1d12a9be81b969448b278a72f2d1f691463958. No marcar ninguna rama integrada por estos conteos; cada divergencia puede contener avances exclusivos.

Siguiente incremento R1.6b: contrato de cuentas de #11 (account_registry y Windows), compatibilidad con F01/F18 y perfil existente. Enriquecimiento UI pendiente, R1 abierto. No se ejecutan validadores ni se fusionan ramas.


## R1.6b.1 — unicidad de identidad nativa sin duplicar registros

- Origen #11 fijado en `7393cc7ec42ecc6ded4f5cb8a533bc15403c17c2`, `codex/account_registry.rs` (blob `3d1453e8dbe803877058e11aeec91e588dc0ab9e`): la transición Staged rechaza una identidad ya ligada a otra cuenta no retirada. #30 ya tiene Registry de recibos, Journal, F01/F18 y publicación asíncrona; no importar un segundo registro.
- Reconciliado el criterio en `profile_journal.rs`: una identidad nativa no nula queda reservada por otra cuenta del mismo owner/proveedor hasta Removed (incluye estados inciertos, revocados y logout incompleto). Se verifica al reservar una identidad conocida, registrar, publicar StageRegistration y activar/recuperar una cuenta pendiente. `onboarding.rs` verifica el recibo antes de invocar el callback de registro externo; el diario lo vuelve a verificar antes del commit. Se conserva el bloqueo y la reconciliación existentes ante errores.
- Cambio prospectivo: no se altera el replay de eventos históricos, esquema ni formatos de recibo. No se deduce identidad de un nombre/email ni se declara que los hosts de ambas ramas generan digests compatibles. Las cuentas antiguas duplicadas no se eliminan ni se considera resuelta su selección histórica. Regresión escrita para mismo slot, identidad distinta, owner separado, cero, incertidumbre y Removed; sin ejecución.
- Comparación Windows: #30 ya contiene SID canónico 0047, `windows_product_credentials`, ACL/principal y controlador Claude; #11 contiene 0045_windows_provider_owner, windows_identity y registro protegido. No importar la migración 0045 ni duplicar el controlador. Pendiente R1.6b.2: reconciliar identidad oficial Codex y namespace de anclas protegidas F18 con backends existentes, revisar política OAuth y los consumidores Windows; la unicidad depende de la identidad revisada y del diario compartido, no demuestra aislamiento físico ni unicidad global entre instalaciones.
- Sin builds, pruebas, validadores, login, migraciones, CI manual ni merge; solo #30. R1 sigue abierto. Siguiente: comparar el contrato de ancla protegida de #11 con los backends F18 de #30, preservando los tags Authority/Vault y el registro F01 vigente.

## R6.1/R6.2a — inventario #14 y binding del pipeline de sincronización

- Núcleo fijado en `fa967106ad531742a60ba7aa781871405b6756ac`, origen #14 `2d33c0bb684dc41247ef37b9bfdfd409289919d4`, ancestro `3fb62ebbf241f3e8fe43a975ef37ebb1190c0dec`. Árboles completos por blob/modo, no truncados: 13 iguales, 4 solo origen, 1329 solo núcleo, 51 divergentes. Los cuatro exclusivos son ADR/evidencias históricas; recuperados sin atribuirles validación actual. Numeración ADR concurrente conservada para trazabilidad, pendiente normalización.
- Revisados transfer, checkpoint, ingress, patch, recovery, pipeline y firmas del runner. No sustituir módulos por versiones de laboratorio: el núcleo ya contiene los contratos de #14, incluida la fence del recibo exacto y deadline de publicación y Secret Service sin prompts del último commit. No se afirma equivalencia semántica completa de los 51 divergentes.
- Conectadas las comprobaciones de ámbito/nodo/epoch de Journal y Store al pipeline existente antes de staging, lectura del head, publicación no-op, captura de ticket, reconciliación y recuperación. Evita aceptar una revisión lógica idéntica observada en el journal de otra encarnación. No añade un nuevo CAS, journal, protocolo o dependencia. Regresión escrita para mismo hash y nodo con otro epoch; no ejecutada.
- Pendiente R6.2b: comparar snapshot/apply, overlay, journal y cambios; revisar los resultados del runner, conectar CAS/pins y autoridad F01, transferencia y controles físicos #5/#29. Conservar bloqueos Windows, pruebas y aceptación separadas. No se fusiona #14 ni se declara cerrada F19.

## R6.2b / R6.3a — revisión de snapshots y fence de cierre remoto

- Origen #14 permanece en 2d33c0bb684dc41247ef37b9bfdfd409289919d4. Comparadas interfaces de apply, apply/intent, overlay, changes, remote_tests y runner con núcleo 34e5dd285693d017552866fd86d5d37d9d4878ae. El núcleo conserva los métodos de #14 y añade errores tipados, índices de backup y controles posteriores; no sustituirlos por el laboratorio. La comparación de firmas no acredita equivalencia de todos los cuerpos.
- Runner: una observación confiable de proceso exacto se conserva incluso si el modelo/backend efectivo no coincide. Se mantiene la cuarentena y el pin hasta cleanup del mismo proceso; no se acepta ausencia genérica ni otro identificador. Los errores posteriores de transición/preparación solicitan parada incierta. No se convierte un recibo no verificado en identidad ni se habilita ejecución física.
- Resultados F19d: la certificación de revisión actual requiere coincidencia entre head independiente, mirror y lease probado, además de éxito. Si las dos observaciones discrepan se conserva el informe sin certificar. No se cambia el significado de stale (relativo al head autoritativo).
- Regresiones escritas, no ejecutadas: cleanup sin proceso o con proceso ajeno tras rechazo de backend mantiene el pin; resultado histórico con head local contradictorio no certifica. Sin cambios de schema, protocolo ni nuevas dependencias.
- Pendiente R6.2c/R6.3b: revisar cuerpos de apply/files, intent, rollback y overlay; vincular materialización del lease a CAS y ejecución física; publicar recibos durables con F01/F18 y conectar reserva externa #5. La identidad de procesos cuya observación no es confiable y reconciliación de reinicio quedan abiertas. No se fusiona #14.

## R6.2c / R6.3b.1 — materialización ligada a head durable y lease

- Núcleo previo e5c6d17b4c776f4d8611383ed89c581feb8655c1. Se reutilizan Mirror, Store, Journal, Snapshot y overlay::capture sin nuevo CAS ni ledger. El pipeline prepara una copia previa a admisión únicamente cuando el head lógico y el registro durable de la misma autoridad coinciden; no concede pin ni lanza procesos.
- Para revisión explícita de una revisión histórica, el pipeline materializa una copia limpia mediante el lease activo exacto y los blobs retenidos del mismo scope/nodo. El chequeo común de Mirror liga hash, secuencia, scope y bytes lógicos al lease y se reutiliza en captura de overlay. Una copia no restaura cambios del trabajo ni permite replay; el host conserva autorización, reloj fresco, presupuesto y cleanup.
- Regresión integrada en el recorrido de publicación/merge de overlay: head anterior rechazado por la ruta de admisión, revisión diferente rechazada por el lease, copia histórica exacta pese al avance del head, y lease liberado no reutilizable. Se escribieron comprobaciones, no se ejecutaron.
- Pendiente R6.3b.2/R6.4: consumidor del runner/daemon con snapshot físico y reserva, recepción durable F01, revocación F18, reconciliación de reinicio y autoridad OS; el store actual sigue siendo laboratorio Unix y no CAS global de producto. Revisar divergencias restantes apply/files e intent y conexiones #5/#29. No se fusiona #14.

## R6.3b.2 — conexión del runner al snapshot durable previo a admisión

- Núcleo previo f4d9122e97b3b36c475d65c255fec8f22d2fbbb0. En el runner F19b existente, prepare_job consume pipeline::prepare_job_overlay para el job exacto, su reserva y revisión, control de sesión y prueba Live; conserva un handle privado de Snapshot sin crear otro supervisor. start_prepared comprueba pin/job/node/scope/revisión, vuelve a verificar los bytes y toma reloj fresco después de I/O antes de llamar a Runner::start. Un intento no se reutiliza aun si falla la admisión. La ruta original de laboratorio sigue disponible para consumidores existentes.
- El host conserva la copia y debe coordinar escritores, confirmar la reserva/pin e aislamiento real y cerrar sólo tras prueba de ausencia de proceso. El handle no es un sandbox, no prueba montaje de sólo lectura ni impide que un host incumpla la custodia; no lanza procesos, no se conecta a un daemon de producción y no registra reserva física ni un recibo durable de ejecución. Error de cierre requiere reconciliación externa. Windows permanece no validado (Store Unix).
- Regresión escrita con Store/Journal físicos: preparación sin pin, expiración en reloj de admisión, pin de otro job rechazado, admisión exacta y no reutilización del handle, cancelación y liberación tras cierre. No ejecutada. Se reutiliza tempfile del workspace únicamente en dev-dependencies; entrada de ai-node-agent en Cargo.lock ajustada manualmente, no regenerada ni validada.
- Pendiente R6.3b.3/R6.4: consumidor host que posea snapshot hasta cleanup, unión con reserva F21/F05 y diario de ejecución F01, correlación F18 cuando aplique, recuperación sin replay y control de nodo/transportes. No se fusiona #14; apply/files e intent todavía requieren revisión de divergencias.

## R6.3b.3 — custodia de snapshot durante ejecución y cierre exacto

- Núcleo previo d71e531263eda931a7c646384679bf8d7132de4c. PreparedJob transfiere su Snapshot al Active del Runner cuando start_prepared crea un registro, incluso si queda incierto. El handle de preparación ya no puede cerrar la copia activa; el host obtiene el path local mediante Start exacto. La admisión legacy permanece sin custodia física, no se declara ruta de producción.
- Mirror::check_release reutiliza la validación del recibo antes de cerrar la copia física. Runner::finish exige limpieza exacta, reserva liberada, supervisor y recibo válido antes del cierre; sólo después libera el pin. Si close falla, conserva ruta y lease, invalida completion y requiere recibo nuevo más ausencia observada, sin borrado automático adicional. Drop de la custodia activa conserva la copia mediante TempDir::into_path de tempfile 3.19.1; no recupera permisos ni persistencia F01.
- Regresiones escritas: preparación ya no puede cerrar snapshot admitido; recibo con evidencia de pin no borra ni libera; cierre válido elimina copia y libera; drop incierto retiene directorio. No ejecutadas. El host aún debe verificar ausencia del árbol y reserva, impedir carreras/reescrituras, registrar durablemente path/identidad y reconciliar huérfanos. No se garantiza limpieza tras crash ni aislamiento Windows.
- Pendiente R6.4/R6.5: enlazar reserva y recibos a F01/F21, controlar revocación y recuperar custodias sin replay; después conectar RPC y UI. R6.2 conserva revisión de apply/files e intent pendiente. No merge ni cambio de dependencias.

## R6.4a — fence F01 común de snapshot, transferencia y reserva

- Núcleo previo 046d8966a35ff0072d30ef4a0e936b4df973934e. F01 ya posee workspace_snapshot_lease, workspace_transfer_receipt, resource_lease, node_identity_epoch y workspace_revision; F21 reserve_agent_attempt escribe intento/reserva en una transacción. No crear otro ledger ni trasladar el scheduler distribuido F20 al runner F19b. #5 fijada en a2096cd862f530178ce827d4660efb93d4757c42: su árbol no contiene sync_metadata/node_metadata, por lo que este contrato usa #30 y la integración de mantenimiento de #5 queda pendiente de comparación específica.
- Añadido Instance::check_remote_agent_snapshot en la autoridad F01 existente: una transacción verifica UID/workspace vigente, head canónico exacto, SnapshotDraft completo, receipt verified exacto, node epoch no revocado/no vencido y ResourceReservation Agent exacta del mismo work_ref, nodo y epoch, sin liberar recursos ni mutar tablas. Rechaza cualquier campo divergente o plazo vencido; usa reloj F01, no el monotónico del runner. No confundir hash del manifest F01 con hash de revisión del protocolo workspace: el host aún debe construir y verificar esa traducción, vincular intento F21, control session y reloj, y consumir este guard antes de efectos. No autoriza por sí solo ni prueba bytes físicos.
- Regresión escrita sobre las APIs canónicas: recibo ausente, reserva/evidencia/UID distintos, caducidad y revocación; ambas reservas siguen retenidas hasta release explícito. No ejecutada. Sin schema, dependencias o lockfile nuevos.
- Pendiente R6.4b/R6.5: consumidor host que enlaza esta comprobación con el runner y el intento F21, recibos de cleanup y release durable, recuperación del path con F01, comparación de maintenance #5 y autoridad F18. R6.2/R6.3 no cerradas; no se fusiona #14.

## R6.4b / R6.5a — intento remoto F21, puente host y cierre durable

- Núcleo previo f8b4a246736b9bbc8539763aa965ff81012243f2. Extraído el mismo guard F01 a una función transaccional interna. record_remote_agent_started enlaza el intento F21 exacto, estado reserved, revisión/política/input receipt, snapshot y transferencia F01, SPKI registrado y sesión vigente en una transacción. El evento running contiene el digest versionado del binding; no es prueba de lanzamiento. running_remote_agent_lease exige ese mismo digest, estado running y los límites efectivos de nodo, presupuesto, inventario, reserva y snapshot. El recorrido offline anterior permanece disponible, pero no puede producir un lease remoto enlazado.
- Nuevo adaptador local Linux opt-in remote-agent-host en ai-daemon: consume Start con custodia del Runner F19b, exige coincidencia con job revisado y sesión F01, parent/attempt/spec/política/modelo. El digest del protocolo incluye scope, control session, modelo, presupuesto, reserva y pin/generación exactos más evidencia de traducción aportada por host. Si falla el write/readback o guard antes de efecto, solicita lost (retención y reconciliación, no confirmación de parada física). Mantiene relojes F01 y monotónico separados. El adaptador publica el resultado sólo para revisión y usa el recibo de cierre del runner para cerrar F21/F01; no activa un endpoint, no lanza un proceso ni autentica una conexión. El driver y la comprobación independiente de correspondencia manifest F01/revisión F19b siguen pendientes; la comparación de scope de daemon es una observación separada y debe revalidarse antes de efectos.
- record_remote_agent_result y reconcile_remote_agent_stop reutilizan los caminos existentes y liberan snapshot y resource lease en la misma transacción que el evento terminal/propuesta. Cierre por parada permitido tras expiración/revocación con evidencia explícita; digest distinto, caminos legacy de resultado/parada o receipt vacío rechazan intentos enlazados. No liberar hold lógico F01 antes del cierre físico: el receipt Runner indica liberación física, no esta transacción. Las APIs de bajo nivel de release siguen siendo trusted-host; no se ha creado un permiso nuevo ni resuelto una liberación fuera de banda. No hay migración nueva; el binding es un digest (no contiene el path ni permite reconstruir el job tras crash); recuperación debe conservar metadata exacta, comparar recibos y resolver ambos holds sin replay. Si el commit es incierto, no reintentar automáticamente. La ruta previa a running fallido, la pérdida del handle, cierre por sesión retirada, releases fuera de banda y autoridad F18 quedan abiertos.
- Regresión del flujo remote-first adaptada y adicional de parada tras reapertura/revocación, con sustitución de snapshot incluso válido, protocolo/SPKI distintos, transición duplicada, bypass legacy y retención hasta cierre exacto. No se ejecutan. Sin nuevas dependencias externas, sin cambios de schema/lockfile, feature de crate existente. No se afirma que el puente compile o sea alcanzable desde la UI/daemon productivo.
- Pendiente R6.5b: path durable/recovery e idempotencia de cierre por recibo, intentos reservados sin running y autoridad de supervisor/F18; comparar maintenance #5, luego conectar driver/transportes #29 y UI. R6.2/R6.3 y #14 siguen abiertas; no merge.

## R6.5b — checkpoint de custodia y reconciliación histórica sin replay

- Núcleo previo a146a0514ffcc631c92f79fdd9f18e2b839af854. F01 conserva autoridad única: inspect_remote_agent_recovery reconstruye intento F21, placement, reserva, snapshot y transferencia desde filas exactas, incluidos SPKI histórico, budget/revisión/política, digest running y estado terminal. La consulta requiere UID local + run/session originales; no exige sesión live para cleanup de un intento histórico y no entrega lease, permiso, path ni payload de resultado. Rechaza sustitución, evento running legacy sin digest y liberaciones parciales o discrepantes; distingue Held, Stopped y ResultRecorded sólo cuando ambas liberaciones y el evento/resultado coinciden.
- reconcile_remote_agent_recovery_stop no relanza y no sintetiza resultados: con prueba de cese aportada por el host, conserva la transición unknown y libera ambas reservas en una transacción con el evento terminal. Si no se confirmó running, sólo acepta la única snapshot del intento/nodo y la evidencia de cierre queda ligada al digest del checkpoint propuesto; no prueba que nunca hubo proceso. Un recibo idéntico ya confirmado devuelve readback sin una nueva escritura; otro recibo/estado se rechaza. Los resultados ya conservados no se transforman en fallos. Si falta snapshot/transfer verified, hay varias candidatas sin running, o se liberó algo fuera de banda, se mantiene bloqueo para investigación; no se corrigen por inferencia.
- ai-daemon: remote-agent-host exige un CustodySlot Linux privado bajo lock cooperativo. Antes de registrar running escribe un checkpoint local create-noclobber y fsync usando helpers existentes de agent_catalog; contiene únicamente referencias, hash del Start, SPKI y binding de dispositivo/inodo de DB/directorio scratch/copia. El digest del protocolo ahora compromete ese binding. El host revalida el checkpoint y path durante admisión y antes de efectos. No se sigue symlink, acepta otra identidad ni borra un árbol; ausencia del path no significa ausencia de proceso. El marcador permanece en errores, se retira sólo después de confirmar cierre físico declarado y readback F01 concordante. La recuperación puede reabrir el slot y observar/conciliar sin recrear un Runner o restaurar permisos. Sólo se guarda un checkpoint por slot, separado de scratch y del ledger; ubicación/capacidad de slots y política de backup dependen del driver futuro. No se afirma protección frente a escritor hostil del mismo UID, durabilidad física comprobada ni recuperación de path previa a la publicación del checkpoint; pérdida de disco, metadata o commit ambiguo exigen investigación. La identidad de proceso/árbol y reserva física la debe verificar el supervisor F05/F18; no se persiste un PID ni se mata automáticamente un proceso.
- Regresiones escritas, no ejecutadas: lectura tras resultado/review/reapertura, cierre de sesión/revocación con binding original, snapshot alternativo/UID/digest incorrectos, recibo idempotente y parada de intento reservado con registro running ausente. Test fuente Linux de lock, reapertura, sustitución de directorio y ausencia sin F01; no prueba crash, señal, supervisor físico ni compilación.
- Comparación #5 fijada en a2096cd862f530178ce827d4660efb93d4757c42: maintenance.rs blob d072f7ebea1dbfb09d7876f90f9bb511500e7d64 frente a 43480924fff7030b6b3d906e006a061fb58b740f en #30. Las firmas históricas de schedule/list/decode difieren en formato; revisados los cuerpos recover_check_jobs, check_queue_snapshot y run_check_job. Núcleo conserva recover básico y añade recovery manteniendo timestamps, snapshot/claim atómico y guard de reloj dentro de transacción; no retroceder a claim/reporte separado de #5 ni mezclar el worker fijo con F21. #5 no contiene delegation_lifecycle, sync_metadata, maintenance_clock ni ADR de guard consultado. No se declara equivalencia completa ni #5 fusionada: quedan supervisor/queries/evidencias propias y sus divergencias.
- Sin cambios SQL, lockfile, dependencias, main/develop ni ejecuciones de validación. Pendiente R6.5c/R6.6: registrar y verificar identidad de ejecución física/recibo F05/F18 independiente, resolver integración de cleanup real incluida la ausencia no certificada, política de slots/restore, revisar remanentes #5 y enlazar driver RPC/mTLS #29 y UI. R6.2/R6.3/#14 siguen abiertos.
