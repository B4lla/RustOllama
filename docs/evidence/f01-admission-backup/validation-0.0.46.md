# Validación — 0.0.46 / F01 journal, restore y lifecycle

**Modo de entrega: desarrollo sin ejecución**, por petición del usuario. No se ha compilado, arrancado el proyecto, ejecutado CI, pruebas Rust, Python ni SQLite. No se aportan resultados nuevos de pruebas ni se declara cerrada ninguna fase. No se han instalado dependencias ni cambiado permisos externos.

| Bloque | Evidencia actual |
|---|---|
| Migración v11 y CLI journal | 2 nuevas pruebas Rust de persistencia, smoke ampliado, 5 pruebas SQL independientes escritas; sin ejecutar |
| Auditoría terminal de restore | 2 pruebas Rust nuevas escritas, sin ejecutar |
| Lifecycle A5/D18 | 3 pruebas unitarias nuevas escritas, listener modificado; sin ejecutar |
| Compatibilidad esquema | Actualizadas expectativas actuales y matriz de migraciones v1–v10; sin ejecutar |
| Entrega | Git local, revisión estática del diff y manifiesto SHA-256 de distribución |

La evidencia histórica de 0.0.45 se conserva en `docs/evidence/f01-journal-lifecycle/validation-0.0.45.md`; no certifica el estado actual. No hay Cargo.lock vigente; sigue pendiente resolver y revisar dependencias y toolchain. Ver comandos y riesgos en `docs/evidence/f01-journal-lifecycle/closure.md`. ADR-047/048; D212–D247 abiertas. La política de lifecycle es un contrato de decisión, no un supervisor de producto completo; el audit de restore no autentica linaje ni autoriza restaurar datos.
