# F09 — multimodal, @diff y selección nativa de adjuntos

D69/D72–D74. multimodal_context (image-lab) prepara exclusivamente RGBA8 local bajo grant y capacidad verificada por host del conjunto modelo+mmproj+runtime+configuración. Reducción de resolución explícita y cap de bytes antes de asignar thumbnail, fingerprint ligado a scope, revisión, original, dimensiones y payload. Revalidación de grant/modelo al acceder a píxeles. CaptionReceipt sólo desde productor local confiable, ligado a request, binding y hash output; importación como Method::Caption distinta de OCR, sin fingir inferencia ni hechos visuales. No ejecuta modelo, no carga tensors, no envía datos ni autoriza export; falta backend efectivo y aislamiento. 

diff_context prepara referencias de hunks completos de un único archivo, captura UTF-8 exacta sin cabeceras, scope/revisión/repo/base/target/comparison/paths/hash, rangos explícitos del parser F08 y presupuesto, sin truncar ni ejecutar Git. Hunk ranges deben cubrir íntegramente la captura; checks de framing, no sustituyen parse_hunks de PR #19 (6b16071). El host debe suministrar capturas frescas autenticadas, excluir secretos, validar diffs y conservar offsets. Item File LocalOnly tokens Unknown; no parche ni mutación. Integración efectiva del parser y render/token count tras merge.

attachment_draft: estado UI independiente de toolkit, candidatos metadata-only desde picker/drop/clipboard/workspace/diff, catálogo limitado y generación para stale UI. Selección de intent local, imágenes sólo visión verificada, folder referencia sin volcar datos, presupuesto de bytes, rechazo de sensibles/ignorados/revocados, revisión explícita y consumo con revalidación de cada autorización por host. Cambio de revisión invalida revisión previa; cambio de modelo retira intención de visión. No lee rutas o clipboard, no crea CAS, no implementa aún handlers GPUI/Floem, no exporta. PR #3 (52330e6) mantiene componentes UI, PR #17 contexto/token cache; integrar después sin duplicar. Los grants siguen siendo contratos de host, no autoridad autenticada.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-context-engine --test attachment_draft
cargo test --locked -p ai-context-engine --features image-lab --test attachment_draft
cargo test --locked -p ai-context-engine --all-features
```
Cinco pruebas escritas, no ejecutadas; sin nueva dependencia, cambio de esquema ni runtime real. Pendientes adaptadores UI/clipboard/drop, parser F08, CAS/ACL/daemon y tokenizer, productor vision/caption/embeddings, sandbox y export consent exacto. No declarar F09 cerrada.
