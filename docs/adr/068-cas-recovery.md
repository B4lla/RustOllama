# ADR-068 — Recuperación y cuarentena F03 lab

Estado: escrito, no compilado ni ejecutado. D27/D28; F00/F01/F02 abiertos.

- SQLite lab v3 con upgrade explícito, journal de operaciones no reutilizables, transiciones limitadas y guard SQL de nuevas refs/blob/lease/reserva de hash activo. Intent persistido antes de efectos; transiciones y reloj de mantenimiento en la misma transacción; lock raíz privada cooperativo, sin auth de operador ni protección de escritores externos. Journal y rutas deterministas por hash de operation ID.
- Reparación por ref viva exacta, original fingerprint observado, sin lease/reserva activa o cierre futuro; stage verificado con cuota y margen, move no-clobber bajo lock, conserva corrupto en staging, completa después de comprobar hash. Reintento explícito admite fronteras conocidas por fingerprints, no muta metadata de referencia. Cancel sólo intent intacto.
- Huérfano nunca registrado, plan dry-run exacto 24h revalidado, cuarentena reversible, confirmación separada para purge e intención persistida antes de unlink. Crash después de move o unlink se reconcilia explícitamente; ausencia no prueba secure erase. No eliminar blobs registrados ni históricos, pendiente representación tombstone físico y reintroducción. No automatismo; staging cuenta en cuota, evidencia dañada conservada.
- 7 pruebas Rust nuevas escritas, no ejecutadas. Sin nuevas dependencias, sin DB producto. Pendiente validación crash/ACL/TOCTOU/OS, autenticación, lease real, GC registrados, migración semántica aplicada, backup y cutover.
