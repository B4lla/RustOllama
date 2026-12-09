# F10 laboratorio — Catálogos diferidos

## Reproducción

Desde raíz, con toolchain y lockfile revisado según README:

```sh
python scripts/validation/f10_fixture_contract.py
cargo test --locked -p ai-tool-broker --test toolset
cargo test --locked -p ai-agent-core --test skills
cargo clippy --locked -p ai-tool-broker -p ai-agent-core --all-targets -- -D warnings
```

El fixture Python verifica únicamente bytes, SHA-256, texto fijo y objeto JSON de los datos sintéticos. Rust no se ejecutó en la entrega. No hay servicio que arrancar ni credenciales necesarias.

## Contratos de uso de laboratorio

| Operación | Resultado |
|---|---|
| `ToolRegistry::new` y `SkillCatalog::new` | Scope exacto con conversación; no autentican |
| `replace` | Revoca revisión anterior, revisa metadata acotada y detecta colisión; todo Off, incluso refresco fallido sin fallback |
| `select` | Cambia modo por host; invalida referencias antiguas |
| `prompt_entries` / `search` | Candidatos always / búsqueda de habilitados, sin schema ni Off; exige TTL vigente |
| `describe` | Comprueba referencia y hash de schema UTF-8 suministrado; no interpreta schema |
| `check_call` | Gate de exposición únicamente, no autorización ni efecto |
| `disconnect` | Revoca catálogo tools; no cancela efectos en vuelo (no existe transporte) |
| `discover` / `activate` | Metadata habilitada / texto SKILL.md exacto, según modo, revisión, scope y SHA-256; no abre archivos |

En producto el host debe validar catálogo, grants y autenticación antes de cualquier selección; `Off` no amplía ni sustituye política obligatoria, y debe excluirse del prompt siguiente. Nunca enviar schema o Markdown al modelo antes de verificar permisos y presupuesto de contexto. Antes de materializar datos se necesita autorización de lectura y, antes de efectos, autorización del broker con args y target validados. Los datos no deben provocar cambios de permiso. Ningún método aplica cambios a una sesión de un proveedor externo.

Casos negativos escritos: scope ajeno, cuenta sin selección, default Off, expiración, reloj hacia atrás, schema alterado, cambio de revisión y desconexión, duplicados, límites, activación sugerida de skill manual, fuente alterada, ruta/nombre inválido, y denegación del broker incluso si exposición está habilitada. Los fixtures son sintéticos y no prueban MCP, YAML, consumo, seguridad real o compatibilidad. Ver ADR-011 y D75–D82.

## Snapshot de turno y validación F10b

`ToolRegistry::snapshot` materializa todos AlwaysExposed y OnDemand explícitos con handle/schema exactos, orden estable y presupuesto agregado (máximo 256 KiB de schemas; no overhead/token count). Off y cambios de revisión revocan snapshots; `check_snapshot` revalida antes de consumo. `schema::Schema` admite sólo objeto raíz cerrado, propiedades requeridas, arrays, string con longitudes por scalar Unicode, integer i64 con límites, boolean y null; rechaza keywords no soportadas, duplicados, floats, refs y NUL. Cap 64 KiB, 128 members, 4096 nodos, profundidad 16 para JSON y 8 para schema, sin resolución remota. Args canonicalizados por orden de claves y hash SHA-256, version-local, no JCS. No garantiza compatibilidad upstream ni seguridad de argumentos semánticos, rutas o URL. El host valida targets, riesgo, scopes y limits efectivos.

Endurecimiento: incarnaciones locales monotónicas de ToolRegistry y Gate, ligadas a handles/snapshots/fingerprint (no durables), rechazo de reconstrucciones con misma revisión; preview exacto de binding/descriptor/args antes de aprobación; TTL limitado también por catálogo. Tres pruebas adicionales escritas, no ejecutadas. El host debe impedir múltiples gates para una misma ejecución real y persistir la identidad antes de dispatch; no hay garantía de exclusión ni anti-replay tras reinicio.
