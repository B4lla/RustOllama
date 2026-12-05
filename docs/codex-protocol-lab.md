# F13 — laboratorio de protocolo Codex

## Alcance y fuentes

PLAN.md F13/F13a mantiene autoridad. Consulta de documentación pública el 2026-12-05:

- https://developers.openai.com/siwc/token-sharing-open-source/codex-app-server — inicio, notificación de inicialización, selección de modelo, thread/resume, streaming y estado terminal; modalidad de token específica, no seleccionada para el producto.
- https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations — límites específicos de esa modalidad y renovación; no extrapolar al resto de modalidades.
- https://github.com/openai/codex/blob/main/codex-rs/app-server/README.md — superficie upstream móvil, cuenta, modelos, threads, permisos y cuotas. No es release fijado ni schema verificado.

No se ha descargado ni ejecutado Codex. No usar estos enlaces como autorización de credenciales, distribución o uso comercial. No inferir entitlement de la lista de modelos ni cuota de suscripción a partir de tokens.

## Componentes escritos

- `codex::classify_line`: clasifica una línea JSON (256 KiB contando terminador). Acepta envelope sin `jsonrpc` o con 2.0; sólo respuestas numéricas positivas del cliente; diferencia notificación y solicitud de servidor; rechaza ambigüedad de campos reconocidos. Payloads se ignoran, no se decodifican ni almacenan; nombres desconocidos se convierten en `Unknown`. El caller debe limitar el reader **antes** de acumular la línea. No es schema validator ni filtro de seguridad global; no registra unknown events completos. El parser puede mantener temporalmente datos en memoria; no promete borrado seguro ni redacción del transporte.
- `codex::Session`: requiere binding F12 nativo, no valida proveedor real; host selecciona adapter y autentica identidad. Cold → AwaitInitialized → Ready → ThreadReady → Running; `Disconnected` es terminal para instancia. `begin` reserva un ticket local (no envío), `reply_from_envelope` correlaciona ID/conexión/clase con `Reply` validado externamente, `reply` admite ticket tipado. `initialized_sent` sólo tras notificación escrita por host. `finish_turn` requiere referencias exactas y outcome explícito. `InterruptAck` no termina el turno; si la finalización llega antes del ack se conserva. `disconnect` descarta RPC pendiente y marca turno en curso/inicio incierto Unknown. No hay retry implícito. `last_failure` sólo conserva el último reply tipado (no el payload ni mapeo HTTP).
- `Session` usa referencias de host (no IDs wire), con revisión y cuenta fijadas. El host debe comprobar origen, pertenencia, unicidad de epoch y mapping durable; no se ofrecen grants. Para la misma cuenta/scope se puede reservar interrupt tras revocación; no es autorización de un efecto y el supervisor debe controlar cancelación real. No hay respuesta automática a server requests.

## Restricciones deliberadas

Un único RPC pendiente y un único thread/turn por conexión; no se manejan eventos previos a respuesta de start, reanudación de turno activo, multiplexación, paginación, aprobación real, dynamic tools o compacción. Si el decoder encuentra orden no soportado, mismatch o respuesta incierta, el host futuro debe detener/reconciliar; no descartar silenciosamente y continuar. IDs de turn repetidos se rechazan durante la instancia (no entre conexiones). Caps de 65.536 tickets y 4.096 turnos son provisionales; no límites oficiales. Los métodos enumerados son nombres documentados, no hay serializador, payload decoder ni código de red. `Reply::Error` supone rechazo definitivo validado; pérdida o efecto ambiguo requiere `disconnect` y reconciliación, nunca reintento automático.

## Validar

```sh
python scripts/validation/f13_fixture_contract.py
cargo test --locked -p ai-provider-gateway --test codex
cargo test --locked -p ai-provider-gateway --test gateway
cargo clippy --locked -p ai-provider-gateway --all-targets -- -D warnings
```

Antes: instalar toolchain fijada, generar y revisar lockfile según README/VALIDATION. Los seis frames compartidos son sintéticos; script Python confirma estructura y canaries, no ejecuta Rust ni mide redacción. Los 17 tests Rust escritos incluyen errores de framing, duplicados, ID reusado, epoch, capacidades, cambio de cuenta, resume, interrupt y estados inciertos. No se valida interoperabilidad. Ver ADR-014/D99–D106 y F13/F13a de PLAN.md para aceptación real.
