# ADR-015 — Contrato de Claude Agent SDK aislado

Estado: provisional. PLAN.md F14/F14a; depende de F12 de producto (abierta).

Reutilizar `ai-provider-gateway` con un módulo puro host-side, sin SDK, runtime adicional ni proceso residente. Separar binding de cuenta/modelo/scope de correlación de worker/query/session. API como único subconjunto del lab; el modo CLI oficial no se implementa ni se ofrece como fallback. No codificar schemas nativos hasta fijar una versión y modalidad autorizada. Referencias y observaciones tipadas del host no constituyen credenciales, permisos ni evidencias autenticadas.

Una query por instancia, orden estricto, una solicitud de permiso pendiente y decisión consumible vinculada a digest/revisión/expiry. El broker efectivo, políticas/hook nativos y el supervisor deben asegurar que un callback no sea un bypass ni una autorización autónoma. Cancelación solicitada no es terminal; EOF sin resultado es Unknown. No automatizar retry ni reusar worker/sesión tras pérdida. No afirmar que terminó el proceso tras terminal. Uso sólo por observación F12, sin coste ni cuota inferidos. Caps y secuencias son provisionales, no límites del SDK.

Gates: F12/F12a/F12b, seguridad F01/F05/F06/F07, release pin y licencias/condiciones, sidecar opcional y supervisión real, cuenta autorizada, decoder versionado, pruebas de permisos/streaming/reanudar/cancelación y uso real. F14a requiere F07b/F10b además de F14. Consultar D107–D114 y `docs/claude-sdk-lab.md`.
