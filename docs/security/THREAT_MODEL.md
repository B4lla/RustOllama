# Threat model inicial (F00, revisión transversal)

Alcance actual: CLI local sin red, sin credenciales, sin persistencia de usuarios, sin ejecución de comandos de modelos; biblioteca de contratos y generador sintético. No hay un sandbox OS implementado. El usuario elige un directorio de confianza para fixtures; se requiere destino inexistente. No ejecutar el generador en directorios manipulables por terceros. Un identificador sintácticamente válido no es prueba de autorización; `Cursor` no autentica peer ni comprueba transiciones de estado.

| Superficie futura | Amenaza | Gate / control exigido por plan |
|---|---|---|
| IPC y event log | Otro usuario local, replay, corrupción, fugas | F01/F01c: ACL/peer identity, limits, atomicidad, redacción y recuperación |
| Workspace y ejecución | Traversal, symlink/junction, procesos hijos, race, Git hooks | F04/F05/F08: containment y sandbox OS, hashes, permisos y cancelación |
| Agent/MCP/web | Inyección de instrucciones, ampliación de permisos, SSRF | F06/F10/F11: broker deny-by-default, schemas, egress, aprobación y aislamiento |
| Proveedores/credenciales | Robo de tokens, mezcla de cuentas, cuotas | F12/F12a: vault OS, scopes, grants, revocación, auth oficial |
| Nodos y RPC | Peer impostor, datos manipulados, RPC inseguro, agotamiento | F19/F20: mTLS control, túnel data-plane, firewall, leases, laboratorio aislado |
| Sync y tests remotos | Sobrescritura, exfiltración, secretos, revisión stale | F19c/d/e: snapshots, CAS, overlays, grants, límites de OS |
| Respuestas interactivas | Payloads maliciosos, acciones repetidas, falso consentimiento | F06b/c/F25e: schema acotado, typed actions, idempotencia, autorización separada |

Pruebas escritas actuales: IDs inválidos, secuencia cero, timestamp invertido, major incompatible, gaps, replay, identidad de stream distinta, versión distinta, overflow y error CLI. No se han ejecutado. Añadir adversariales reales al implementar cada superficie. No habilitar un servicio de red o auth por mera existencia de contrato.

## F03 laboratorio CAS (0.0.4)

SHA-256 comprueba integridad, no autenticidad, permisos ni licencia. Metadata GGUF es entrada no confiable; se acota su lectura y no se ejecuta código de modelo. Root privado y lock cooperativo limitan escritores honestos, no impiden TOCTOU ni acceso de otro usuario con permisos. Se rechazan links directos y reparse points, hardlinks Unix en archivos de entrada/almacén; Windows ACL, hardlinks, ancestros y propietario pendientes. Staging y metadata no incluidos en cuota de blobs; disco lleno y crash pueden dejar huérfanos, no hay GC automático. Los manifiestos no son autoridad de ejecución. Sin red, token, downloads, leases o permisos de proyecto. Ver ADR-004; impedir integración hasta verificar estos gates.


## F04 laboratorio (no frontera de seguridad)

- Riesgos: resolución path seguida de I/O y rename no atómicos respecto a un adversario; hardlinks Windows, mount points, alias, ACL, archivos de control manipulados, plaintext de checkpoints, conflictos externos, error posterior al rename, almacenamiento sin cuota global.
- Mitigación provisional: sólo copia privada y descartable, sin secretos ni otros escritores; paths lógicos estrictos, symlink/reparse check, hardlinks Unix, canonical containment, límites, lock cooperativo, hash previo y segunda verificación, checkpoint previo create-only, rollback post-hash. No hay autorización OS ni sandbox; no usar con agente, IPC o red.
- Gate: validar APIs por handle, ownership, acceso a metadatos/ACL, race tests, integridad de checkpoints y durabilidad por plataforma antes de exposición. D33–D39.


## F05 laboratorio (no sandbox)

- `Policy` es lógica pura dentro de un proceso de confianza. Cualquier código Rust con acceso al constructor puede definir reglas; no autentica al usuario ni separa privilegios. No exponer constructores, approve ni exec-probe a agentes, MCP o IPC. `Approval` y `Authorized` no son serializables ni clonables; su consumo por valor evita reutilización accidental en el proceso, no replay distribuido.
- `execute_trusted` ejecuta bajo la identidad del operador. El hash esperado sólo vincula bytes, no certifica origen; la ventana TOCTOU antes de spawn, DLL/dependencias, rutas de ancestros y scripts siguen siendo riesgos. CWD, limpieza de entorno y argv separado no impiden lectura de disco, red, ejecución de otros procesos ni interpretación de argumentos por el programa. No usar con modelos, repos no confiables o secretos.
- Límites de salida y tiempo del hijo directo, no de memoria/CPU/disco ni descendientes. Puede quedar proceso huérfano. La salida se considera datos no confiables; el CLI sólo la imprime en JSON si se solicita; no persistirla automáticamente. No se implementa detector universal de secretos.
- Gates de producto: identidad y ACL de F01/F04; aislamiento OS validado, cancelación de árbol y límites, grants revocables, auditoría redacted, pruebas adversariales y política de egress antes de conectar F06. D40–D46.

## F06 laboratorio (sin efectos)

- La única entrada de modelo es propuesta JSON o texto final. Los campos de autorización, tiempo, usage, revisión y evidencia pertenecen al host confiable, no al modelo. El contrato rechaza tools no habilitadas y perfiles de test desconocidos; no ejecuta texto libre. Paths validados sintácticamente no sustituyen contención por handle, ni el ticket sustituye el sandbox/IPC autenticado.
- El broker se reevalúa en autorización, con fingerprint ligado a run/call/revisión/args. La unicidad del run es precondición del host; no existe almacenamiento durable, revocación después de dispatch ni protección distribuida contra replay. No exponer constructores ni observaciones a datos no confiables.
- Presupuesto de tokens condicionado al tokenizer y límite real del adapter (no existe aún); uso incompleto se etiqueta. El deadline necesita `tick` o llamada de host; cancelación sólo cambia estado. Efectos ambiguos no se reintentan; se marca reconciliación pendiente. Un resultado referenciado no prueba integridad del artefacto sin verificador real. Texto final sigue no verificado y no debe presentarse como prueba de éxito de tarea.
- Gate: no integrar F06 sin F02/F04/F05, identidad y journal de F01c, tests de efectos reales, redacción de argumentos/salidas, verificación de revisión, cancelación de árbol y pruebas adversariales. D47–D53.

## F16 — Automatizaciones (laboratorio)

Riesgos: duplicación al reiniciar, lease obsoleta, reloj retrocede, DST ambiguo, cuenta vencida, escalada por tarea programada, fuga de contexto/secretos, efectos sin revisión. El contrato de ocurrencias limita intentos y conserva Unknown hasta reconciliación; no concede permisos ni acredita liberación física. SQL aislado verifica claves e índices, no exactly-once externo. Revalidar identidad, política y cuenta al reclamar/despachar/renovar y en cada tool; operaciones destructivas requieren revisión F05/F06. El host debe imponer límites monotónicos, fencing durable, idempotencia por efecto y no transferir secretos al Optiplex. No integrar hasta superar F01/F06/F12/F15 y D124–D132.

## F17 — Marketplace (laboratorio)

Una ficha de catálogo nunca es autorización ni prueba de procedencia. No ejecutar código, abrir endpoints ni guardar credenciales desde manifests. Las observaciones de cuenta son referencias exactas y expirables, no tokens. Cambios de catálogo/grants y desconexión deben invalidar snapshots; el preflight no sustituye F05/F10 ni aprobación específica. Pendientes: verificación de publisher/SDK, SSRF, DNS rebinding, audience, OAuth, aislamiento concurrente, redacción y proxy central. El formato portable sólo admite tema/idioma; no exporta referencias de cuenta, rutas ni secretos. La aplicación persistente y el borrado de datos requieren controles independientes.

## F19 — Plano de control (laboratorio)

Huellas, confirmaciones, sesiones, endpoints, métricas y grants son recibos del host confiable; no son prueba criptográfica ni se aceptan desde wire. Riesgos pendientes: MITM/pairing, replay entre reinicios, rotación y revocación, spoofing de métricas, binding/rutas asimétricas, IPv6 scope, flood, exposición RPC y egress de artefactos. No abrir listeners ni túneles ni usar el registro como autorización efectiva. TTL/epoch/lease se comprueban en memoria con reloj del host; incertidumbre preservada hasta confirmación exacta. Revocar control no acredita parada de datos. Gates: mTLS y autorización por mensaje, trust store, fencing durable, firewall, túnel independiente, caps y pruebas adversariales y físicas F18/F19a. D151–D159.

## F25 — Preflight de entrega (no autoridad de publicación)

El manifiesto SHA256 sólo demuestra coincidencia de bytes, no firma ni confianza. El diagnóstico de fuente requiere un checkout privado sin escritores concurrentes, rechaza links/reparse points y entradas Git no regulares, y no imprime contenido ante fallos. No es una frontera frente a repos hostiles, ni verifica secretos, binarios, dependencias o recibos. No existe intake de evidencia firmada ni aprobación estable en esta versión; los estados sintéticos no habilitan nada. Ver `RELEASE_AUDIT.md` y ADR-026.

## F01-R1 — Journal integrity (partial)

Corrupt or inconsistent history can produce false recovery state. Explicit offline check, backup and restore reject semantic inconsistency using the existing schema. Replay validates stored protocol version and within-page sequence/timestamp; startup checks active projection before recovery. No repair, no automatic re-execution and no change to identity/ACL assumptions. Diagnostic output is bounded, but scan cost is unmeasured. This is not a guarantee of trust for hostile SQLite inputs, full-history checks at startup or tamper resistance; A02/A04 remain open.
