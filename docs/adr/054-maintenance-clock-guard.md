# ADR-054 — Protección temporal del supervisor fijo

Estado: código de laboratorio escrito; aceptación pendiente. Extiende ADR-053; no modifica el esquema 12, el plan V6 ni A1–A5.

- El worker compara UTC epoch ms con tiempo monotónico local entre observaciones. Un retroceso UTC/monotónico o diferencia absoluta de deltas mayor de 2 s bloquea el guard durante todo el batch. El margen es defensivo, no una política de producto. No hay fuente horaria externa ni persistencia del guard.
- Observar antes de recovery, sweep, selección, claim y finish y antes del resumen. El callback de persistencia recibe el tiempo real de la consulta; no puede sustituirlo. Un rechazo previo a claim no modifica job/journal; rechazo antes de finish deja running para recuperación unknown, sin reintento.
- Stop se verifica otra vez antes del claim; no aborta un resultado ya reclamado. Conserva la política de drain y los límites del supervisor anterior. No se garantiza atomicidad entre muestra de reloj, señal y efecto SQL, ni detección de cambios entre muestras o acumulación de pequeñas desviaciones.
- Los comandos offline anteriores mantienen su contrato, incluida ejecución manual con reloj de pared. No se convierte el worker en servicio residente ni se autoriza trabajo de agente. Guard sólo supervisado; no habilita IPC.

Gate: Rust/SQLx/CLI no ejecutados. Validar ajustes de reloj y suspensión en Windows/Linux, fallos de proceso y persistencia, skew acumulado, relojes entre reinicios, límites y seguridad. Identidad, autorización, calendario, motivos durables, fencing y backup de producto siguen pendientes.

## Incremento: desviación acumulada y reinicio

El guard compara cada muestra con la anterior y con la primera del batch, incluida la apertura de almacenamiento y el handshake. Un error de lectura UTC bloquea el guard. Tras recuperación conservadora, el supervisor comprueba que UTC no sea anterior a la máxima proyección durable de mantenimiento. Si lo es, no despacha ni expira trabajos; no retrocede timestamps ni reintenta IDs unknown. No es una fuente horaria externa: no detecta suspensión si ambos relojes avanzan por igual, ni saltos que se compensan entre muestras. Los comandos offline mantienen su contrato. Cuatro pruebas añadidas, sin ejecución. Sin migraciones ni dependencias nuevas; reconciliación con #1/#5 pendiente.

## Incremento: expiración guardada, despertar tardío y recuperación de salida

- El supervisor toma la muestra real de UTC dentro de la transacción de expiración, después de leer el suelo durable. Rechaza un reloj inválido o stop antes de mutar y conserva el journal. La API offline con timestamp explícito sigue intacta.
- El timer opt-in conserva su límite y compara el despertar con su deadline monotónico. Una tardanza superior al margen existente de 2 s bloquea el batch incluso con deltas UTC/monotónico concordantes. Es una heurística conservadora: puede detectar desprogramación o carga, no garantiza detectar suspensión.
- Tras recovery inicial correcto, un error del batch intenta clasificar cualquier claim de mantenimiento running como unknown antes de cerrar la instancia. Conserva updated_ms y started_ms: no inventa hora del resultado ni ejecuta otra vez. Si falla la escritura, el siguiente arranque conserva el recovery previo. No se toca otro run, ni se recupera antes de la autorización R.
- Seis pruebas nuevas escritas: una de reloj, tres de SQLite y dos de subprocess. No se han ejecutado. Sin migraciones, dependencias ni nueva autoridad. Reconciliación #1/#5 y políticas D212+ pendientes.
