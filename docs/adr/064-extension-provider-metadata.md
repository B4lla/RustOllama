# ADR-064 — Extensiones, catálogo y proveedores v21/v22
Estado: código offline escrito, no ejecutado. Sin dependencia, migración ni efecto externo.

- Instalación declarada, revisión de manifest CAS y permisos hash, activación versionada (None desactiva), retiro condicionado por versión, DDL exige desactivar y revocar cuentas. Selección de skill por scope exacto, versión y revisión activa. Sin herencia, instalación física o autoejecución.
- Cuenta connector por instalación/epoch, referencia opaca de vault; rotación tras revocación. Catalog revision + descriptores + sello atómicos; máximo defensivo 256. Lectura sólo latest sellado, epoch vivo, versión activa y TTL, sin fallback. Exposición por scope exacto, ancestry, tool y catálogo, no equivale a grant. Revocación es lógica.
- Cuenta proveedor por epoch y billing; API se puede inventariar pero DDL impide binding de sesión y turno con API. A2 mantiene presupuesto adicional cero. Capabilities versionadas y actuales; thread binding inmutable, turn compara account epoch y revisión capability esperada. No proveedor real.
- Receipts de uso versionados, unknown distinto de cero, no agregación ni cálculo de coste; datos declarados por host. Inventarios paginados 64, sin vault refs en lecturas. UID y timestamps aportados no autentican.
- Pendientes: auth/vault/OAuth, import/verificación de manifest/schema, adapters/catálogo remoto, selección efectiva, reloj fiable, grants/revoke runtime, reconciliación, historial de extensiones/catálogos completo y scopes cerrados. F00/F01/F10/F12/F13/F14/F17 abiertas. A1–A5 intactas.
