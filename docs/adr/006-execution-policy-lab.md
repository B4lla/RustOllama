# ADR-006 — Broker de permisos y ejecución manual acotada

Estado: **provisional, laboratorio F05 sin integración**. Dependencia F04 abierta.

## Contexto
F05 separa shell humana y herramienta estructurada; exige política por acción/scope, sandbox OS verificable, ciclo de vida de árbol, terminal nativa. F00/F01 y F04 no han superado gates. La política no sustituye al aislamiento.

## Decisión provisional
Dos crates pequeños: `ai-tool-broker` sin I/O, reutiliza IDs de dominio; `ai-terminal` usa Tokio ya fijado y SHA-256. No introducir una biblioteca PTY ni mecanismo OS sin spike. Scope exacto (owner/workspace/project/conversation), acción separada, no regla = deny, conflicto deny > ask > allow. La aprobación se vincula a una huella construida por el adaptador y es consumible por valor, con caducidad comprobada al autorizar y antes de lanzar. El CLI local crea una regla ask exacta sólo tras flag de consentimiento manual. Identidad sintética, no autenticación.

El proceso estructurado usa ruta absoluta, argv sin wrapper shell, CWD privado, entorno limpio y stdin cerrado. Se revalida hash y ruta antes de spawn; no garantiza atomicidad ni autenticidad. Captura conjunta acotada y plazo de proceso; resultado incluye estado y evidencia de reaping del hijo directo. No hay red del producto, ni endpoint, ni ejecución de agente. No se considera seguro para código no confiable.

## Alternativas y gates
PTY portable-pty/ConPTY y emulador alacritty_terminal siguen candidatos del plan. Job Objects/process groups y sandbox real necesitan investigación y pruebas OS. No adoptar `cwd` como sandbox. D40–D46 registran decisiones de política, plataforma y límites. No promover este ejecutor a herramienta de agente hasta cerrar F04/F05 y autorización efectiva; no confundir test de fixture con compatibilidad de terminal.
