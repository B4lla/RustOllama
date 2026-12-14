# F15: seleccionar un GGUF por subagente sin sustituir sus pesos

La CLI de Linux permite elegir y consultar un GGUF ya importado en un almacén
privado existente. La instancia resuelve el propietario local y la conversación
activa; luego el catálogo comprueba el identificador de subagente y la revisión.
Seleccionar fija tanto el manifiesto como el SHA-256 de los pesos. No descarga,
importa ni carga modelos, no concede permisos ni inicia tareas. Un cambio
posterior de rol puede conservar la selección; una edición genérica no puede
introducir una referencia fijada sin pasar por la comprobación.

El almacén comprueba el contenido (límite de 512 MiB de la ruta CPU F15 actual).
No se crea un almacén inexistente, y se rechazan modelos ausentes, corruptos e
identificadores no canónicos. Repetir exactamente la selección con la revisión
actual no altera el catálogo. Un fallo de comprobación no cambia la selección
anterior. La respuesta no contiene rutas ni metadatos declarados por el modelo:
el campo `runtime_validated: false` distingue integridad de compatibilidad.

El supervisor local de prueba abre el perfil guardado con revisión exacta. La
planificación y admisión comparan el modelo y los pesos de la observación: el
mismo identificador con pesos distintos no es candidato, sin sustitución ni
fallback. El bridge vuelve a verificar los artefactos antes de lanzar CPU. Las
concesiones, la evidencia y la reserva siguen siendo exigibles por separado;
el perfil no autoriza ejecutar. Un run mantiene su revisión capturada.

## Prueba manual

Sobre una instancia existente con dueño local vinculado, un chat activo ligado
a un proyecto y un perfil ya creado, estas órdenes usan sólo material local:

```sh
cargo build --locked -p ai-daemon -p ai-model-store
D=target/debug/ai-daemon
M=target/debug/model-store-probe
# Variables: INSTANCE, CHAT, CATALOG, AGENT, STORE (privado y ya inicializado).
"$M" list "$STORE" 128
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" list
# Copiar REV y MANIFEST de las salidas anteriores.
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" select-model "$REV" "$AGENT" "$STORE" "$MANIFEST"
# Copiar NEW_REV de la respuesta anterior.
"$D" subagents "$INSTANCE" "$CHAT" "$CATALOG" model "$NEW_REV" "$AGENT" "$STORE"
```

`cargo test --locked -p ai-model-store` y
`cargo test --locked -p ai-daemon --test agent_catalog selects_a_verified`
validan apertura sin escritura, límites de verificación, cambio entre dos
referencias, revisión obsoleta, otra conversación y corrupción del mismo tamaño.
Para la prueba de inferencia, preparar las variables y el bridge v3 de
[la guía de contabilidad](f15-local-task-resource-accounting.md) y ejecutar
`cargo test --locked -p ai-daemon --test agent_catalog real_worker_uses_the_model_pinned -- --ignored --nocapture`.
Usa un GGUF sintético instalado en el almacén, rechaza un candidato con otros
pesos y genera 3 tokens después de procesar 5 desde el blob seleccionado.

## Pendiente

La ejecución desde el agente principal de producto y el panel nativo aún no
usan esta ruta. El test no valida hardware remoto, Windows, aceleradores,
calidad del modelo, permisos activos de herramientas ni autoasignación. Los
nombres antiguos se conservan como preferencias de catálogo sin verificación.
La revalidación cubre el contenido, no procedencia, licencia ni compatibilidad.
No sustituye la política F21 de recursos compartidos ni el supervisor de nodos.
