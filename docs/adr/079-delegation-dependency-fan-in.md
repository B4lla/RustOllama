# ADR-079 — Fan-in de dependencias verificadas

Estado: incremento offline escrito, aceptación pendiente.

El lector devuelve datos no confiables estructurados por task/hash/model/uso declarado y contenido, únicamente para las dependencias directas del target sellado queued/read-only con fence exacto, run vivo y deadline vigente. No permite elegir fuentes arbitrarias ni mezclar runs. Los resultados deben estar aceptados con evidencia a fecha declarada, tener placement v33, artefacto vivo y no patch. El preflight de cantidad/bytes/uso es completo, cada lectura verifica CAS y el conjunto de metadata se revalida al final. No se devuelve un bundle parcial; una raíz devuelve un conjunto vacío. Orden ordinal determinista. Readiness descarta resultados legacy sin placement, sin afirmar integridad física. No hay nueva migración.

Límites técnicos provisionales: hasta 128 fuentes, 64 KiB por fuente y 8 MiB agregados; el host declara límite de uso. No se calcula tokenización del prompt, no se sintetiza ni se inserta en contexto. No hay auth, snapshot físico atómico, grants, transporte, ejecución, reserva o binding durable del bundle a una admisión. El host debe revalidar antes de cualquier efecto futuro. No se adopta legacy ni se cierran gates.
