# F17a — catálogo offline de conectores y revisión de versiones

D133/D136/D139. Catálogo local JSON v1 estricto y acotado (2 MiB, 1024 entradas), metadata tipada por id/version/publisher/origen/licencia/protocolo/transporte/riesgo/capabilities/hash. URL HTTPS conservadora sin query/credenciales/fragmentos, sin DNS ni garantía de egress. No incluir tokens/configuración ejecutable en campos; no es detector de secretos en texto libre. No publicar los cinco conectores como verificados: las etiquetas iniciales existentes siguen siendo labels. Importación atómica por digest, evidencia por entrada exacta suministrada por host, distingue unverified/publisher reviewed/signature verified (no verifica firmas por sí misma). Catálogo desconectado navegable con estado expirado, filtros y paginación estable ligada a scope/epoch/revision/filtro. Exporta bytes de caché sin confianza ni instalaciones, host debe persistir digest/TTL y ACL por separado.

Registro metadata-only de install/update/rollback/remove con preview de versión anterior/nueva, revisión Ask exacta, TTL candidato 5 min, nonce host, revisión del catálogo y política revalidada, sin Allow implícito. Rollback únicamente a versiones previamente instaladas y aún presentes/revisadas; no semver ni downgrade automático. Local stdio exige evidencia de firma del host y hash artefacto, pero no instala ni ejecuta binario. Integración con ConnectorManager existente: install_reviewed/uninstall invalidan cuentas y exposiciones, no reconectan. No persistencia autoritativa de instalaciones, no verificación real de publisher/firmas, no fetch Registry, OAuth, vault, proxy MCP, package manager, UI, ni integración con snapshot PR #13. No se declaran endpoints reales ni se conectan cuentas. Host debe vincular ambos managers al mismo scope y epoch, mantener exclusión mutua, reconciliar cambios de permisos y guardar historial autorizado. Revisar serde/serde_json existentes del workspace. No tocar inferencia distribuida, NPU ni navegador.

## Validación diferida
```sh
cargo generate-lockfile
cargo test --locked -p ai-tool-broker --test marketplace_catalog
cargo test --locked -p ai-tool-broker
cargo clippy --locked -p ai-tool-broker --all-targets -- -D warnings
```
Seis pruebas escritas, no ejecutadas; pendiente integración duradera y firma real, registro oficial, conectores sandbox y UI. No cerrar F17.

## Consumidor CLI de catálogo

connector-marketplace lista seeds y consulta snapshots offline filtrables con SHA/TTL originales, paginación interna, JSON y trust/instalación/conexión explícitamente desconocidos. No infiere endpoints o licencias de seeds. Sin credenciales, instalación ni autorización por hashes; operador local. Desarrollo sin compilación/validación solicitada.

## MCP remoto personalizado

`custom::draft_entry`, `preview_custom_remote` y `apply_custom_remote` permiten añadir manualmente una entrada HTTPS al catálogo de conversación, con metadatos desconocidos explícitos y aprobación exacta. OperatorReviewed separado de publisher/signature; restauración offline vuelve Unverified, no instala ni concede acceso. Configuración de cuentas y persistencia requieren autoridad del host.
