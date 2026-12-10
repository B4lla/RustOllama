# ADR-014 — Inspección y lifecycle Codex aislados

Estado: provisional. Fuente PLAN.md F13/F13a; F12/F12a/F12b abiertas.

## Decisión

Reutilizar `ai-provider-gateway`, sin añadir otro crate ni segundo harness. Separar clasificación de una línea JSON de la máquina de estados. `serde` y `serde_json` ya están fijados en workspace; no se añade SDK. El clasificador sólo retiene ID de respuesta positivo numérico generado por cliente, tipo de envelope y enum de métodos conocidos. Descarta parámetros, resultado/error, nombre desconocido e ID de solicitud del servidor. Rechaza duplicados de campos reconocidos; no valida campos desconocidos o payloads internos. La presencia de `result`/`error` no certifica el esquema ni éxito del turno. No persistir datos ni responder automáticamente.

El lifecycle usa el binding nativo F12 y referencias internas suministradas por host confiable. No se acredita que el binding corresponda a Codex real. Se exige inicialización y confirmación de `initialized`, un RPC pendiente y un turno activo; se reserva un ID monotónico por conexión nueva y se correlaciona el reply tipado con ticket y conexión. Revalidación antes de nuevas operaciones, cancelación local intentada para el mismo scope/cuenta incluso si expiró/revocó. Un ack de interrupt no es resultado; terminal explícito o Unknown tras desconexión. Error tipado suministrado por host se conserva sin fallback. Ante eventos prematuros, mismatch, pérdida de conexión o respuesta incierta, el futuro host debe pausar/reconciliar; no continuar automáticamente. No se resuelve multiplexación, buffering de eventos tempranos o mapping durable. Las restricciones del lab son defensivas, no límites del servidor ni de producto.

## Gates

F12 de producto y controles de F01/F05/F06/F07 necesarios; verificar release oficial, generar schemas, transporte y supervisor, login/modalidad autorizada, vault, dos cuentas, permisos efectivos, mapping, streaming, errores, cuota y pruebas reales. F13a requiere F07b/F10b además de F13. Los documentos públicos son referencia de métodos, no prueba de compatibilidad; no se fija una versión sin binario/schema verificados. D99–D106 y `docs/codex-protocol-lab.md` contienen riesgos y reproducción.

Ampliación F13: logout oficial en child exclusivo separado tras revocación durable, sin parámetros ni refresh; ACK vacío no terminal, readback sin cuenta/identidad y evidencia de salida independiente antes de cerrar claim LoggingOut. No se afirma revocación global ni integración de registry/daemon. Ver `docs/evidence/f13-codex-native-logout/closure.md`.

Ampliación F13: revisión fresca externa obligatoria para pinned polling; señales de auth/limit tipadas y correlacionadas cercan lease e invalidan cuota sin convertir snapshots en revocación. Process solicita terminación del hijo directo; reap, journal fence y revisión de efectos quedan bajo host. Ver `docs/evidence/f13-codex-active-auth/closure.md`.

Ampliación F13: lectura de cuotas oficial ligada al hilo revisado, snapshot completo sin sumar vista histórica y multi-bucket; sparse invalida, ordinaryUsageAllowed/credits/spend son observaciones no autorización. Sin reset credit redemption ni reserve fallback.

F13 tools Codex: pinned decode de item/commandExecution/requestApproval y item/fileChange/requestApproval, digest de wire y efecto canónico independiente, preview redactado y grant Ask consumible; nueva ruta de respuesta pinned revalida auth, efecto y política antes de staging y escritura. TTL también limita espera de serverRequest/resolved. Diff turn/diff/updated acotado y correlacionado, evidencia solamente, no aplica parches. Rechaza stdin/humanCommand, callback múltiple, environment, grantRoot, network y policy amendments; perfil actual read-only/never no se modifica, file approval sólo cancel, no habilita edición real ni garantiza que todos los comandos nativos pasen por aprobación. Host callbacks default deny. Cinco tests escritos no ejecutados. Sin deps/SQL; PR #13 y #18 intactas. Pendiente perfil workspace-write explícito, sandbox OS/efectos, item patch exacto, diff UI, host y broker real, fixtures y aceptación.
