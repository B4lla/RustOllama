# F17 D29/D30 — descarga de origen y CDN por salto

Hugging Face resolve por SHA commit y filename revisado; Ollama Registry v2 legado blobs/sha256: exacto, sin derivar alias mutable. Referencias https://huggingface.co/docs/xet/file-id ; https://huggingface.co/docs/hub/main/models-downloading ; https://pkg.go.dev/github.com/ollama/ollama/transfer . DownloadReview separado, fingerprint de owner/entry/license/origen/evidencia/TTL, catálogo CAS y confirmación; Spec upstream con job estable para misma procedencia y origen, review expira en máximo 5 min. Rango ligado a expiración; adapter antiguo rechaza upstream. Session con cuota requerida en nuevo adapter. Open/append/install lab anteriores siguen accesibles al host confiable, no constituyen gate de producto.

Feature download-http-lab: Hop opaco sin Debug/Clone, 3 redirects como máximo, ventana total 120 s y expiración review, URL absoluta canónica HTTPS <=4096, sin fragment/credenciales/puerto explícito, sin auto redirect, sin proxy, TLS hostname y peer pin, RemotePolicy exact allowlist de cada host (no wildcard ni allowlist CDN inventada), DNS y Ask GET separados por hop y range. Location sólo memoria; no imprimir query firmada ni errores reqwest. Sin headers auth/cookies, Range/If-Range exactos; 206 y ETag fuerte y tamaño verificables por Session, final SHA256/GGUF existente. Redirect no escribe checkpoint. Sin relative redirects, auth/challenge, retries automáticos, Xet nativo ni garantía de que proveedores reales emitan 206/ETag fuerte idénticos entre hops. No conexión real; host debe renovar review para nuevas sesiones, validar reloj/autoridad y política, reservar cuota y evitar leak por logging. Tres pruebas escritas, no ejecutadas; pendiente integración host, pruebas HTTP fixtures, lifecycle completo y compatibilidad real.
```sh
cargo test --locked -p ai-model-store --features download-http-lab --test upstream
cargo test --locked -p ai-model-store --features download-http-lab --lib
```

## Renovación y separación de vías

Upstream exige open_upstream con cuota y ventana [issued,expires); open/open_with_quota, append e install legacy rechazan Spec upstream. renew_upstream conserva checkpoint sólo ante job/entry/origen/owner idénticos y ventana posterior, invalida rangos anteriores. Append upstream exclusivo del adapter comprueba ventana y cuota antes de escribir; install_upstream requiere autorización viva a través de copia y fence host hasta publicación, no promete revertir CAS inerte ante revocación tardía. Una prueba adicional escrita, no ejecutada. Sin retries automáticos.
