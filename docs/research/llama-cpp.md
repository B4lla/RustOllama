# llama.cpp — revisión documental inicial F00c

Fuente consultada: https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md (rama mutable, consulta de esta entrega). Documenta `/health` público, `/v1/chat/completions`, API de modelos, `--host`, `--port`, `--alias`, `--parallel`, `--no-webui`, `--api-key-file`, y offload por capas. Se usa solo como referencia de interfaz, no se copia código upstream. Las opciones del probe deben contrastarse con `--help` del binario seleccionado.

Otras fuentes del plan para auditar a commit fijo: https://github.com/ggml-org/llama.cpp/tree/master/tools/rpc y https://github.com/ggml-org/llama.cpp/tree/master/tools/llama-bench (confirmar ubicación exacta en commit); https://github.com/ggml-org/llama.cpp/blob/master/LICENSE y https://github.com/ggml-org/ggml/blob/master/docs/gguf.md. No se han inspeccionado a commit fijo ni auditado las licencias o issues; pendiente F00b. La lectura GGUF se limita al prefijo little-endian v2/v3 y no valida tensores ni contenido.

Decisión provisional: adaptar API del proceso oficial, no copiar ni modificar kernels. Falta fijar commit y verificar compatibilidad CPU/CUDA, CUDA+Arc RPC, modelos y licencias, comportamiento SSE real, flags, perfiles de seguridad y redistribución. No se ha ejecutado ningún runtime. No se confunde autenticación HTTP de laboratorio con IPC autenticado ni seguridad RPC.
