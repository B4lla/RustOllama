# F15: registro previo al lanzamiento y diagnóstico tras interrupción

Un supervisor obtiene una captura a partir de una reserva exacta y todavía
vigente del coordinador, y llama a `record_dispatch_intent` **antes** de
contactar al worker. El gateway revisa la sesión y descarta capturas de
tareas en espera. Si no queda confirmada la escritura, el host no debe
lanzar. El adaptador no arranca ningún proceso ni conecta con nodos.

El registro guarda ámbito, identidad de run/epoch y tarea, nodo, presupuesto
y una huella de la reserva. No guarda el fence ni el handle original, el
prompt o credenciales. Bajo el mismo lock y publicación atómica del catálogo,
rechaza un segundo registro del mismo intento, incluso si es idéntico: ya
pudo haber originado un lanzamiento. También bloquea una nueva reserva del
mismo nodo mientras exista un intento no resuelto dentro de ese catálogo.
No sustituye al ledger físico de recursos ni protege entre catálogos.

Tras una caída, la consulta offline marca como no resueltos los intentos sin
historial terminal. No sabe si el worker llegó a arrancar, sigue vivo o
liberó recursos. Nunca emite autorización para reintentar o liberar un
worker. Solo clasifica el intento como cerrado si el historial de confianza
incluye la misma tarea, agente, nodo, presupuesto y huella; una coincidencia
solo por IDs no basta. Historiales anteriores sin huella siguen legibles, pero
no pueden conciliar un intento. Límite: 1.024 intentos y 1 MiB; sin borrado ni
rotación automáticos.

```sh
cargo test --locked -p ai-agent-core
cargo test --locked -p ai-daemon --test agent_catalog --test smoke --test crash_recovery
cargo build --locked -p ai-daemon
target/debug/ai-daemon lab-agent-catalog recovery <dir-privado> <owner> <workspace> <project> <chat>
```

En la rama histórica sin lockfile: primero `cargo generate-lockfile`.
La prueba mata con SIGKILL un **proceso de prueba** después de confirmar el
registro. Otro proceso consulta el intento como no resuelto y no lo ejecuta.
No se detuvo un worker real: quedan por conectar el supervisor físico, la
reconciliación contra el worker verdadero y el ledger, la UI y Windows.
