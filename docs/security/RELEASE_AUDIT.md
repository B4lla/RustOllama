# F25 — Auditoría de release, incremento 0.0.26

Estado: **sólo desarrollo; prohibida la clasificación estable**. Fuente normativa: PLAN.md F25, §13, §§18, 20.10, 21.6, 22.6–22.7. Esta revisión de repositorio no es un pentest, certificación, auditoría de upstream ni validación física. `release-gates.json` registra 26 fases base, 46 microfases y 12 controles transversales. `partial` indica material de laboratorio o preparación, nunca aceptación. `required_review` exige revisión para cerrar F25: no convierte automáticamente toda función P1 en P0. `provider_conditional` exige resolver alcance y soporte según proveedor; `optional` corresponde a F23/F23a/F24 y F11c si no se publica. No se ha aprobado ninguna exclusión adicional.

## Hallazgos y acciones priorizadas

| ID | Hallazgo de revisión | Evidencia del repositorio | Próxima acción antes de exposición |
|---|---|---|---|
| A01 | Lockfile vigente ausente y build sin verificar | Cargo.toml, scripts/validate.*, CI bootstrap provisional; referencia histórica F00 | Resolver dependencias y MSRV; fijar lock, ejecutar fmt/clippy/tests/build en Windows y Linux, revisar dependencias y licencias |
| A02 | Identidad, ACL y contención incompletas | ADR-002, ADR-005, ADR-006, THREAT_MODEL.md; terminal sólo hijo directo, `env_clear` no sandbox | Aislamiento OS, rutas por handle, permisos y árbol de procesos; adversarial TOCTOU, junction y crash |
| A03 | Auth y autorización remota no demostradas | docs/provider-gateway-lab.md, docs/control-plane-lab.md | Vault, scopes, mTLS, grants, revocación y separación de datos/control; no activar listeners ni adapters |
| A04 | Recuperación parcial y no replay no probado end-to-end | docs/scheduler-lab.md, ADR-002 | Probar muerte real de procesos, disco lleno, corrupción, restore, pérdida nodo y efectos ambiguos; no repetir automáticamente |
| A05 | Contexto, herramientas y respuestas sin evaluación real | docs/agent-core-lab.md, docs/lazy-catalog-lab.md, docs/CAPABILITIES.md | Suites adversariales y tareas reales F25b/d/e; validar grounding, loop, límites, schemas y consentimiento separado |
| A06 | Sin medidas de consumo ni UI utilizable | docs/performance/BUDGETS.md, docs/experiments-lab.md | F25a/c: idle 30 min, soak 8h, 20 ciclos, 100 turnos, 10k mensajes; aplicar §13, medir hijos/GPU, teclado y latencia |
| A07 | Sin evidencia de aceptación física | docs/node-agent-lab.md, docs/distributed-inference-lab.md, docs/accelerator-lab.md | Ejecutar matriz de hardware objetivo, baseline, calidad y fallos; separar delegación independiente de RPC |
| A08 | Cadena de distribución no definida ni verificada | PLAN.md F25, PENDIENTE.md, decisiones anteriores | SBOM, escaneo secrets, code signing, actualizaciones verificadas y rollback, instalador y plantilla LXC/OCI; no empaquetar binarios como release |
| A09 | Preflight de fuente no es autoridad | scripts/release_preflight.py | Definir evidencia ligada a revisión/entorno, autoridad de aceptación, aprobación de excepciones y verificación independiente |

## Cómo reproducir este incremento

Desde una copia privada y limpia con Git y Python 3 (sólo herramientas de desarrollo):

```sh
python -B scripts/validation/f25_preflight_contract.py
python -B scripts/release_preflight.py
```

El segundo comando emite JSON, código **1** cuando el diagnóstico es válido pero release no aceptada, **2** si integridad/estructura/Git no se pueden comprobar; nunca 0 en esta versión. Los consumidores deben tratar ambos como no publicable. Compara los SHA256 de todos los archivos versionados excepto el propio manifiesto, verifica cobertura, plan original, limpieza de Git, lockfile versionado y cobertura de gates. No ejecuta binarios de producto, red, modelos, tools ni proveedores. No acepta una cadena `accepted` ni un recibo externo para aprobar la publicación. No sustituye `git fsck --full`, firma, análisis de secretos o dependencias; los hashes no autentican al autor. Usar bytes originales del ZIP, no checkout con conversión de EOL; la herramienta sólo está validada en Linux. Requiere checkout confiable sin escritores concurrentes; no es sandbox ni verificador para repos hostiles. No imprimir contenido de archivos ante fallo.

## Evidencia futura requerida

- F25a/c: mediciones originales por OS/hardware/build, configuración, duración, baseline y comparación con §13; identificar regresiones y excepciones aprobadas, no inventar números.
- F25b: adversarial y A/B sobre las tareas enumeradas en F25, identidad, permisos, deadlines, retry budgets, cancelación, concurrencia, backpressure, reconciliación de efectos y fallos; no simular continuación KV.
- F25d: conectores por proveedor, skills, Workbench, compacción, historial, scopes, permisos, consumo y revocación; no equiparar fixture y proveedor real.
- F25e: modelos locales pequeños y externos autorizados, accesibilidad, interacción V6, recuperación y anti-loop; F11c si se publica.
- Entrega: documentación de configuración, troubleshooting y límites; instalación/actualización/rollback firmados y probados; sin telemetría por defecto, cloud opt-in; backups y migraciones recuperables.

Prioridad de trabajo: volver a F00/F00a/F00b y lockfile/build; F01/F04/F05 antes de exponer agente o transporte. Los 84 registros están abiertos o parciales; no hay aceptación verificable. Las fases experimentales pueden quedar fuera de release sin eliminar sus requisitos del plan.

### Follow-up 0.0.27 — A04 (partial)

F01-R1 adds journal semantic checks and offline `ai-daemon check`; replay rejects invalid versions/within-page gaps and active recovery checks the final projection before writing. SQL-level regression checks executed independently, not Rust/daemon. A04 and all gates remain open; see ADR-027 and D212–D215. No acceptance or change of release authority.
