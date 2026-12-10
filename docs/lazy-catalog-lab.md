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

## Skill Studio e instrucciones locales (F10/F10a)

Feature opcional `skill-studio-lab`: `skills::studio::parse_skill`, `review_package`, `review_update`, `inspect_resource`, `review_catalog` y `SkillCatalog::replace_packages`. El host aporta contenido y recursos ya leídos con permiso, se inspeccionan hashes y se elige exactamente un review por nombre, incluso sin duplicado; el catálogo queda Off. Ningún allowed-tools otorga permiso. No se escriben archivos, no se interpreta código ni se resuelven enlaces Markdown.

`skills::instructions::resolve` recibe candidatos AGENTS.md previamente autorizados para un scope de proyecto/chat y una ruta relativa. Orden global/workspace/proyecto/directorio ancestro, refs por origen/hash, duplicados a igual nivel rechazados y materialización separada con revalidación. No sustituye políticas de seguridad, ni descubre ficheros, ni decide contradicciones semánticas.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_studio --test instructions --test skills
cargo clippy --locked -p ai-agent-core --all-targets --features skill-studio-lab -- -D warnings
```

Sin ejecución. Ver `docs/evidence/f10-skill-studio-core/closure.md`.
