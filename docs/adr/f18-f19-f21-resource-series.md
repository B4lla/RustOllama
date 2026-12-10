# ADR — F18/F19/F21: observación local y series comparables

Estado: incremento independiente, no aceptación. D143/D145/D149/D158/D169–D174 avanzan parcialmente. Sin nuevas dependencias, migraciones, procesos externos, llamadas remotas ni cambios en versión.

Linux: lectura acotada de /proc y cgroup v2 canónico, límites visibles por familia, N/D si faltan ancestros/ficheros. memory.high reduce el bound diagnóstico de forma conservadora; no es límite duro. CPU quota se compara por ratio exacto y no se confunde cpuset con cuota. Deltas requieren epoch y monotonicidad suministrados por futuro host; resets son desconocidos. Reservable sigue null, no asumir cobertura oculta. Windows nativo sigue pendiente de APIs aprobadas y validación.

Series: conserva artefactos y fallos, no selecciona éxito aislado. Warmup + cinco repeticiones mínimo D169, p95 provisional >=20, comparación por margen explícito y rangos sin solape; no es significancia ni ranking automático. No inventa recibos físicos ni autentica hashes; agregados separados de planning::Receipt. Falta colector, persistencia, invalidación, evidencia física, autoridad de reservas y gates. 20 pruebas escritas, no ejecutadas.
