# ADR-012 — Política de acceso web sin transporte

Estado: provisional. F11 producto depende de F05/F09 aceptadas (PLAN.md §4). F11a/F11b/F11c conservan sus propios gates. No se introduce un browser-host ni un cliente HTTP.

## Decisión

Reutilizar `ai-tool-broker::web_policy`, sin crates ni dependencias nuevos. Separar el acceso del agente (fetch sin navegador) de WebView2 y preview localhost. La política sólo acepta un subconjunto deliberadamente estrecho de destinos HTTPS: DNS ASCII minúsculas, puerto implícito 443, path explícito, sin credenciales, fragmentos, nombres locales, IP literal ni IDN. Allowlist exacta sin comodines ni herencia. Internet comienza OFF; el host confiable puede cambiarlo, nunca el contenido remoto. La resolución DNS también es un efecto de red y tiene fingerprint separado del GET. El broker existente mantiene el deny-by-default. Ningún método autoriza por sí solo ni ejecuta efectos.

Antes de DNS, comprobar scope, toggle, URL y contador de redirects; después, exigir respuesta no vacía, acotada y totalmente compatible con la política de IPv4 de laboratorio. Toda respuesta IPv6, incluso mapped IPv4, se rechaza; bloquear rangos especiales y la IP virtual de plataforma Azure. No es una lista exhaustiva ni una prueba de SSRF. El futuro adaptador debe fijar el peer antes del connect, no volver a resolver, no usar proxies o redirects automáticos, verificar TLS con hostname original y el socket efectivo, contrastar URL y request target con parser auditado, separar la autorización DNS y GET e impedir reutilizar un plan obsoleto. No se acepta una comprobación de peer posterior como protección suficiente. Revalidar la política justo antes de cada efecto; revocar/cancelar efectos en vuelo requiere host y diseño concurrente real.

El fingerprint versionado liga operación, URL exacta, contador, presupuestos y (para GET) IP/puerto. Scope se liga mediante `Request`, no dentro del hash. No liga todavía el resolvedor, headers, timeout, identidad de sesión ni estado de policy; nunca usarlo como ticket durable. El contador de redirect es suministrado por host confiable, no se interpreta HTTP Location ni se sigue ningún redirect. Los límites de bytes wire y decoded son independientes y acumulables si el host conserva un solo contador por fetch; fallo sticky. No acotan asignaciones previas del host ni headers/tiempo/memoria; no hay decoder. No se almacenan ni muestran URLs en logs.

## Gates

No habilitar tráfico real hasta verificar F05/F09 y los controles F01/F06 pertinentes. Resolver parser/transport/TLS, DNS y clasificación de direcciones, política de red del SO, control de puertos y registro de procesos del workspace, permisos de navegador, extracción/citas y presupuestos de recursos. F11a requiere host WebView2 bajo demanda, aislamiento IPC/perfil, cierre y mediciones Windows; F11b requiere editor F04c; F11c requiere F06b. D83–D90 registran incógnitas. No hay compatibilidad ni rendimiento acreditado.
