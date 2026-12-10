# F03 mantenimiento CAS — validación diferida

7 pruebas Rust nuevas escritas y una ampliada, no ejecutadas.

```sh
cargo test --locked -p ai-model-store --features shared-cas-lab --test store
cargo clippy --locked -p ai-model-store --all-targets --features shared-cas-lab -- -D warnings
```

Escenarios: reserva persistente/consumo, cuota concurrente lógica, cancelación scope exacto, tombstone, gracia tras reopen, invalidación por ref y reserva, reloj atrás, fechas futuras, cancelación de scan, corrupción, huérfano, upgrade v1 poblado, preview legacy. Faltan crash real, concurrencia y disk full, permisos Windows, reloj y auth confiables, sweep y reparación, runtime y cutover. No cerrar F03.
