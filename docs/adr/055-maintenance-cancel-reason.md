# ADR-055 — Motivo terminal de cancelación de mantenimiento

Estado: código de laboratorio escrito, aceptación pendiente. Extiende ADR-047/053/054.

- Migración 13 aditiva: columna nullable `cancel_reason` en la proyección de job. Los cancelados históricos conservan NULL, leído como desconocido. Las nuevas cancelaciones registran en el mismo UPDATE `operator`, `window_expired` o `restore_quarantine`. El journal v11 sigue registrando la transición y hora atómicamente; el motivo se conserva en la proyección terminal inmutable, no como nuevo evento independiente.
- Guard de esquema exige motivo en nuevas cancelaciones, vencimiento con ventana y hora compatible, cuarentena sin ventana y sin cambiar tiempo de proyección. Los guards existentes impiden alterar terminales. No es prueba autenticada del operador ni del origen SQL; la integridad comprueba coherencia, no autenticidad.
- SQL legacy se conserva para esquemas anteriores y pruebas históricas. Restaurar v13 añade cuarentena explícita; restaurar v1–v12 conserva versión y no inventa causa al migrar. Auditoría actual sólo acepta una cuarentena explícita exacta de pendiente y compara motivos terminales, por lo que antiguos resultados pueden requerir revisión. Ventanas siguen bloqueando copia/auditoría.
- Inventario distingue columnas v1–v12 y v13, manifiesto lógico exige esquema actual 13; no se modifica formato cifrado inexistente. No hay permisos nuevos ni cambios de F00/F16.

Sin ejecución ni dependencias nuevas. A1–A5 intactas, D212–D247 abiertas.
