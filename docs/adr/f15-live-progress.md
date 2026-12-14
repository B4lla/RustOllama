# F15: progreso local real, revisión y cierre durable

El bridge de llama.cpp transmite contadores mientras carga el modelo,
evalúa el prompt y toma muestras de tokens. No publica texto parcial.
La ruta en Linux es: **bridge → pipe → supervisor → observador local**.
El resultado completo se abre para revisión solo después de comprobar
su integridad y confirmar la salida del proceso.

- El perfil `lab-f15-llama-pipe-v2` exige actualizar el bridge y volver a
  comprobar su SHA-256 junto con el del GGUF. La reserva identifica el
  perfil, la versión y los hashes exactos; un binario v1 o una secuencia
  incompleta no se interpretan como v2.
- Los encabezados `F15P` son de 16 bytes y no llevan texto. Se acepta
  una fase de carga, un contador de prompt y hasta 64 contadores
  consecutivos de muestras (incluida una muestra EOS si existe). Se
  valida monotonicidad, orden y presupuesto. El `F15G` final debe
  coincidir con ambos contadores, respetar el tope de 8 KiB y terminar
  en EOF con salida exitosa. Ni el último contador ni un frame de
  resultado aislado prueban que el proceso haya terminado.
- El host local suscribe el handle exacto de una sesión viva. El canal
  conserva solo la última observación: un lector lento no acumula
  memoria ni frena la generación. El host debe cancelar si revoca la
  autorización de la sesión; el plazo se comprueba durante el
  trabajo. El observador no es un capability del proveedor, no se
  expone en la red, no permite transferir un resultado y no consulta
  el proceso con polling.
- Los contadores son provisionales hasta confirmar salida y resultado.
  Una cancelación, expiración o salida no confirmada sustituye el
  progreso sin arrastrar tokens ni publicar un resultado. No se
  escriben contadores parciales en el historial.
- Tras una revisión explícita, `checkpoint_reviewed` guarda solo el
  recibo del handle exacto en el catálogo que admitió el worker. No
  vuelve a aplicar la revisión, así que se puede repetir si falla la
  escritura. Antes de revisar se rechaza; después, el recibo permite
  consultar los metadatos vía `status` y continuar una tarea dependiente
  ya autorizada. El archivo final debe coincidir con ese recibo, y la
  devolución al padre sigue requiriendo su aprobación separada.

## Cómo verificar

Compilar la versión actual del bridge con [llama.cpp y los pesos
sintéticos fijados](f15-local-gguf-delegation.md). Linux, Rust 1.85.1:

```sh
cargo test --locked --offline -p ai-agent-core --test delegation --test delegation_gateway --test orchestration
cargo test --locked --offline -p ai-daemon --lib --test agent_catalog --test smoke --test crash_recovery
cargo clippy --locked --offline -p ai-daemon --lib --test agent_catalog -- -D warnings
cargo build --locked --offline -p ai-daemon
RUSTOLLAMA_F15_LLAMA_BRIDGE=/tmp/f15-cpu-bridge \
RUSTOLLAMA_F15_GGUF=/ruta/absoluta/fixture.gguf \
  cargo test --locked --offline -p ai-daemon --test agent_catalog real_ -- --ignored --nocapture
```

Las pruebas ven progreso real de llama.cpp antes de la revisión. Dos
tareas consecutivas pasan por progreso, revisión, recibo y archivo; el
segundo lanzamiento exige que el primero esté revisado y registrado.
Otra prueba cancela al observar generación real y confirma que la CLI
muestra cancelación sin tokens archivados. Se rechazan frames
repetidos, saltos, tamaños excesivos y finales contradictorios.
No se valida interfaz nativa, proveedor real, Windows ni remoto.
