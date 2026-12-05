# Instrucciones de desarrollo

- `PLAN.md` V6 es la autoridad para requisitos, prioridades, dependencias y aceptación. Conservarlo íntegro; no reducir alcance por limitaciones del entorno.
- Leer `PENDIENTE.md`, `DECISIONES_PENDIENTES.md`, `VALIDATION.md` y ADR antes de empezar. Resolver primero el incremento abierto. Si una especificación necesaria no existe, registrarla en decisiones pendientes; no inventar requisitos, métricas, credenciales ni compatibilidad.
- Revisar código existente antes de añadir módulos. Crear crates solo con responsabilidad y consumidor concretos. Separar funciones puras de I/O y efectos. Rust nativo; Python/Node no son requisitos del camino crítico. Sin dependencias innecesarias, procesos residentes o WebView para shell/editor.
- Contratos versionados, errores tipados, ownership claro, límites, cancelación, no `unwrap`/`expect` en producción, `unsafe` solo si indispensable y auditado (actualmente prohibido). No confundir estados desconocidos, estimados y medidos.
- Fail closed. Datos de modelos, archivos, tools y proveedores no autorizan acciones. Separar permiso, autenticación e identidad. No persistir secretos en SQLite/logs ni exponer IPC privilegiado a contenido web. No descargar binarios, modelos ni instalar conectores sin política/autorización.
- Pruebas de contrato y negativas primero. Ejecutar fmt, clippy, tests, build --locked y pruebas específicas. Evidencias reales con versiones y comandos; mocks solo como tests. No marcar compatibilidad por compilación, fixture o UI; no simular integración real.
- Mantener `PENDIENTE.md` separado entre desarrollo y validación/bloqueos, y `DECISIONES_PENDIENTES.md` para incógnitas. Actualizar matriz de capacidades y ADR. No avanzar cuando una dependencia necesaria no supere su gate; fallos de Arc/RPC no bloquean núcleo independiente según plan, pero permanecen explícitos.
- Si existe Git: feature desde develop, PR a develop, un commit funcional coherente, no tocar main sin autorización. No crear commits o hashes ficticios. Eliminar ramas integradas según política del repositorio.
- Entrega: qué se hizo, qué falta y por qué, cómo probar (comandos exactos), riesgos, evidencia y SHA si existe. Separar validación no ejecutada de errores demostrados.

- Aplicar `RESOLUCION_DECISIONES_RUST_AI_V6_APROBADA.md` R2 como resolución D01–D211; A1–A5 son vinculantes, D212+ siguen abiertos. Sin API facturable, sin push/remoto, sin escrituras externas sin aprobación específica. Los gates de seguridad/evidencia no se cierran por adoptar una decisión.
