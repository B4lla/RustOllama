# ADR — F20: supervisor de ejecución conjunta

Estado: incremento independiente, no aceptación. D160–D168 abiertas.
Usar un coordinador puro de 2–3 nodos, spec revisada y fence exacto por
participante. Separar reserva, grant de datos y evidencia de aislamiento;
ningún digest es autorización ni prueba criptográfica. Arranque remoto
antes de coordinador, verificación de runtime/protocolo y placement,
heartbeat/TTL y deadlines; no replanificar ni migrar KV durante ejecución.
Fallo, cancelación, pérdida o revocación detienen el conjunto. Una salida
válida no es cierre terminal hasta ausencia positiva y liberación de todos.
Stop repetible con fence exacto, incluso si launch está en vuelo. No hay
retry implícito. Checkpoint opaco en memoria no sustituye persistencia
autenticada, dispatch atómico ni reloj tras reboot; recovery abortivo.
No abre red ni ejecuta procesos, no integra reservas de F21 ni F19 real.
16 pruebas escritas, no ejecutadas; sin cambio de dependencias/migraciones.
