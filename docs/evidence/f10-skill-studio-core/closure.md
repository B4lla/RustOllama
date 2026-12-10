# Skill Studio core — F10/F10a

Escrito sin ejecución.

| Bloque | Pruebas nuevas |
|---|---:|
| Frontmatter YAML, CRLF, tipos/duplicados/aliases/limites | 3 |
| Recursos, review, actualización | 3 |
| Catálogo y elección explícita | 2 |
| AGENTS.md precedencia, ambigüedad, drift y separación de permisos | 4 |

Tras resolver y versionar Cargo.lock y revisar yaml-rust2:

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_studio --test instructions --test skills
cargo clippy --locked -p ai-agent-core --all-targets --features skill-studio-lab -- -D warnings
```

Pendientes corpus oficial, fuzz/DoS, links, compatibilidad Unicode, FS/ACL, permisos autenticados y snapshot de recursos por turno. No se declara F10 cerrada.

## Biblioteca de skills (incremento)

CRUD en memoria, importación/exportación de paquetes revisados, asignaciones workspace/proyecto/conversación con override Off, revisión optimista, revocación al editar o eliminar, descubrimiento y materialización diferida por ámbito y hash. Seis pruebas Rust nuevas escritas, no ejecutadas. El host todavía debe aportar autorización, persistencia, lectura/escritura física, UI y conexión al proveedor. Los scripts no se materializan como contexto ni se ejecutan.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_library
```

## Snapshot, archivos y contexto por turno

Codec binario v1 acotado y canónico, receipt independiente, restauración con revalidación de paquetes, identidad y membresía, lectura/escritura por streams; importación física SKILL.md o carpeta y exportación no destructiva a staging, rechazo de links, tamaños y paths; ensamblado de fragmentos no confiables AGENTS + skill + recursos UTF-8 explícitos, presupuesto y revalidación. Seis pruebas escritas (una sólo Unix), no ejecutadas. El host debe implementar CAS/commit de receipt y bytes, ACL/contención de handles, publicación atómica, tokenizer y envío a proveedor; el FS exige árbol autorizado y sin escritores concurrentes. No se toca la migración compartida.

```sh
cargo test --locked -p ai-agent-core --features skill-studio-lab --test skill_storage_context
```
