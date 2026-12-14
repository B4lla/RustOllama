# ADR-055 — Artefactos F11c

Estado: laboratorio sobre PR #16, sin ejecución. Numeración a reconciliar.

Reutilizar Pool con modo Artifact exclusivo, manifest ordenado y binding exactos, Ask explícito, aprobación consumible, origen/perfil únicos, red y permisos desactivados, no IPC privilegiado. Sólo recursos virtuales declarados con hash y UTF-8, ningún file/URL fallback. Host verifica aislamiento real, CSP, recursos y cleanup; no renderer ni ejecución. TTL/idle provisionales. Inert text para documentos y código. Integrar F06b y host físico antes de exposición. 18 pruebas escritas, no ejecutadas.

Ampliación F11c: origen e ID de revisión únicos en el Pool incluso entre Gate distintos; alias de directorios por casefold rechazados, no renovar evidencia ya expirada, inicio/idle acotados, máximo 256 recursos servidos/8 MiB acumulados por preview, mismatch de hash cuarentena. Calculator nativa de enteros acotados con inputs/rango/paso, DAG de operaciones tipadas sin eval, cambios atómicos y revisión local. Export de un archivo nuevo exclusivamente con Write/Ask y aprobación distinta, source/destino/policy/scope/TTL exactos, create-new verificado, Unknown/reconcile sin replay. No escritura/ejecución física, UI, ZIP o publicación. Seis pruebas adicionales escritas, no ejecutadas; integración F06b, host y journal pendientes. Límites provisionales.


Visor inerte F11: `browser::local_view::Panel` implementa un lote de fuentes
revisado, pestañas y navegación, lectura paginada y búsqueda literal.
El CLI verifica manifest, tamaño, SHA-256 y ruta regular antes de ofrecer
comandos JSONL versionados. HTML/CSS/JS sólo como texto. No sustituye el
host WebView2 ni la integración del Workbench. Ver
[guía local](../local-source-browser.md).

En el laboratorio Windows, el visor nativo presenta una copia de la página
activa en el host WebView2 opcional. El productor es la sesión verificada en
memoria. La tubería tras el frame sólo vincula la vida del hijo a la del
visor; no ofrece capacidad de ejecutar acciones ni navegar. El Workbench,
el aislamiento a nivel de OS y el preview activo conservan sus gates.
