# ADR — F19a/F20/F23: relay de datos acotado

Estado: laboratorio, no aceptación. D157/D161/D164/D165 abiertas.
Separar data pump de control y autenticación. Sólo endpoint RPC loopback
exacto (worker conecta, coordinator recibe socket local). Canal remoto
ya autenticado/cifrado por host; trait genérico no autentica ni prueba TLS,
no exponer a wire/UI, no abrir listener ni proxy arbitrario.
Permit consume binding de fence, reservation/grant/route, peer y canal.
One-shot revocation, plazo absoluto sin renovación, idle, dos buffers
acotados, cuotas direccionales, half-close y stop al fallar, sin replay.
Contadores read/written son plaintext aceptado, no wire o confirmación.
No sustituye autorización durable, supervisor, firewall, mTLS ni cleanup.
Feature net de tokio fijado en workspace; revisar lockfile. 15 pruebas
escritas no ejecutadas (2 loopback). Ver docs/rpc-data-relay-lab.md.
