# ADR-098: Sobre cifrado autenticado para copias de laboratorio

**Estado:** biblioteca y publicación de fixtures revisados. No activa copias
reales, no añade CLI de claves y no cambia los checks D243/D244 de producto.

## Formato v1 de laboratorio

El identificador/versionado, la sal aleatoria de 32 bytes y el nonce aleatorio de
12 bytes forman la cabecera externa autenticada. Se deriva una clave nueva por
archivo con HKDF-SHA-256 y contexto específico, a partir de una clave raíz de 32
bytes de alta entropía dedicada a backups; no se aceptan contraseñas ni tokens
de proveedores para derivar claves. Se usa ChaCha20-Poly1305 de ring para el
cifrado autenticado. La longitud del archivo se observa externamente; nombre,
almacenamiento y duración no quedan ocultos. No hay identificadores de cuentas,
rutas o huellas de contenido en la cabecera.

El payload autenticado contiene versión SQLite, longitud y bytes de una
instantánea, y un máximo de 4096 blobs ordenados por SHA-256 sin duplicados. Cada
blob se coteja con su longitud y huella; se rechazan bytes sobrantes, encabezados
incoherentes y cuerpos mayores de 32 MiB. No se entrega ningún byte descifrado
hasta comprobar la etiqueta y toda la estructura. Los buffers propietarios de
clave y plaintext se limpian al liberarse; esto no garantiza que el sistema
operativo impida paginación, volcados ni otras copias de la memoria. Un archivo
válido no demuestra que su contenido esté autorizado ni que conserve linaje
vigente.

## Publicación y revisión de prueba

`seal_reviewed_fixture_file` recibe un fixture SQLite que ya existe y su recibo
exacto. Verifica los datos bajo los bloqueos locales de origen/destino, conserva
el guarda que bloquea historial, catálogo y CAS reales y no crea archivos
plaintext nuevos. Escribe y sincroniza únicamente el ciphertext en temporal y
publica sin reemplazar el destino. En Linux sincroniza el directorio; si ese
paso falla se informa publicación con durabilidad desconocida. No garantiza
durabilidad del directorio en otras plataformas. `review_sealed_fixture_file`
autentica y devuelve el recibo del SQLite sin extraerlo en disco. No se abre una
base descifrada ni se restaura en producción.

No hay copia en vivo ni biblioteca externa de gestión de claves. Quedan
pendientes el vault de plataforma, recuperación/rotación de claves, inventario
de exportación que excluya secretos, soporte acotado para archivos grandes,
reconciliación autenticada de supresiones, staging operativo y restauración en
aislamiento. No se usa un digest como sustituto del cifrado ni de la autoridad.

## Reproducción

```sh
cargo test --locked -p ai-persistence backup_envelope
cargo test --locked -p ai-persistence --test backup_envelope
cargo test --locked -p ai-daemon --test smoke --test crash_recovery
```

Primitivas: [ring AEAD](https://docs.rs/ring/0.17.14/ring/aead/) y
[ring HKDF](https://docs.rs/ring/0.17.14/ring/hkdf/). La elección del sobre no
declara interoperabilidad ni un formato estable de producción.
