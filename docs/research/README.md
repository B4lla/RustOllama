# F00b — índice de investigación de upstream

El plan §14 contiene la investigación documental previa. La revisión de UI ya tiene paquetes y commits identificados, con inventarios de dependencias para Windows. La evidencia de cada candidato se registra en su informe.

Para cada candidato crear un informe individual con URL, commit/tag exacto, rutas fuente inspeccionadas, licencia/SPDX por componente y transitivas, issues relevantes, mantenimiento, patrón de reutilización, riesgo, decisión (reuse/adapt/reference/reject) y prueba/benchmark reproducible.

| Proyecto | Revisar en fase correspondiente |
|---|---|
| [Zed/GPUI](gpui.md), [Lapce/Floem](floem.md) | F00a: UI, renderer, accesibilidad y licencias directas. Auditoría transitiva de textos y redistribución pendiente. |
| Alacritty/portable-pty | F00/F05: ANSI, grid, scrollback, ConPTY y licencias |
| Ollama, llama.cpp/GGML | F00b/c/F02: supervisor, RPC, eviction, flags reales y seguridad |
| Jan, exo, Distributed Llama, netferencer | F00b/F20: patrones de UX, topología y comparativas, no importar stacks enteros |
| OpenVINO/GenAI | F00c/F22: NPU/iGPU, modelos verificados, profiling y drivers |
| Codex app-server, Claude Agent SDK/CLI | F00/F12–F14: protocolos oficiales, permisos, versiones, condiciones de distribución |
| ripgrep, Tree-sitter | F04: búsqueda/parse, licencias y límites |
| Syncthing, rsync, Bazel REAPI, notify | F04b/F19c/d: sync, manifests, watchers, snapshots y conflictos |
| Git Credential Manager, vault OS | F12a: credenciales y grants, no almacenar tokens en DB |
| MCP registry, Agent Skills, conectores oficiales | F10/F17: auth, scopes, schemas y compatibilidad |
| D2 y renderizadores nativos | F04d: layout y licencias |

Las incidencias concretas de llama.cpp y Ollama están en PLAN.md §14; convertirlas en pruebas de regresión cuando exista una versión fija y runtime real. No afirmar que siguen abiertas ni que afectan a este proyecto sin reproducir.
