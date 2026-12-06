# ADR-054 — Inventario consistente de cola fija

Estado: implementación de laboratorio escrita, aceptación pendiente. Extiende ADR-053; no altera V6 ni permisos.

- Una observación UTC explícita y una transacción de lectura unen la partición de pendientes y la consulta de selección existente. Los jobs ordinarios son elegibles igual que antes; ventanas half-open. Candidato ausente si hay un running. Los terminales no cuentan como pendientes.
- La partición se comprueba sin overflow, y se valida la relación entre futuras y próximo inicio, running y candidato. No hay reserva, autorización ni garantía de claim posterior.
- `lab-check-queue` informa del instante, recuentos, candidato y próximo inicio sin materializar expiraciones. El supervisor conserva la selección y claim condicionales. Si no hay candidato y quedan vencidos, consume otra iteración del batch antes de esperar; no espera cuando hay un running. Cada limpieza conserva el límite de 128 y el batch mantiene su límite existente; no hay bucle ilimitado ni polling. El resumen final proviene de una única observación.
- Sin cambios SQL DDL, formato de journal, identidad, permisos, recurrencia, almacenamiento o backup. La vista puede quedar obsoleta al retornar; no sirve como prueba de seguridad ni de reloj físico. El coste agregado y los casos de concurrencia requieren evidencia.

A1–A5 intactas; D212–D247 abiertas. Rust/SQL/CLI y pruebas no ejecutadas.
