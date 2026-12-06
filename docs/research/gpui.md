# GPUI · revisión F00a/F00b

## Paquete publicado

Se examinó [gpui 0.2.2](https://docs.rs/crate/gpui/0.2.2/source/Cargo.toml) del registro crates.io. El SHA-256 del paquete en la resolución es `979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707`. Cargo señala el commit `69e2130295c2649963eb639fc70b4f2ee8ea1624` y un árbol modificado. La procedencia se fija por paquete y checksum. El manifiesto declara Apache-2.0 y el paquete incluye el [texto de licencia](https://docs.rs/crate/gpui/0.2.2/source/LICENSE-APACHE). [Metadato VCS](https://docs.rs/crate/gpui/0.2.2/source/.cargo_vcs_info.json).

La resolución independiente para Windows x64, con los features por defecto, contiene 477 paquetes de registro según `cargo metadata --filter-platform`. Todos declaran una expresión de licencia. Queda revisar los textos de terceros, los avisos y el contenido incorporado antes de redistribuir. El paquete también exige serde a partir de 1.0.221 y serde_json a partir de 1.0.144, mientras el workspace fija exactamente 1.0.219 y 1.0.140. La prueba se hizo con un manifiesto aislado.

- **FAIL en Rust 1.85.1.** La resolución eligió `ar_archive_writer 0.5.1` y rustc rechazó dos cadenas `if let` con E0658.
- **PASS en Rust 1.100.1.** Pasó `cargo check --locked --offline --target x86_64-pc-windows-msvc` con el mismo lockfile y MSVC 14.44. Este resultado valida compilación del código, con ejecución gráfica y mediciones pendientes.

El paquete incluye la [lista virtualizada `uniform_list`](https://docs.rs/crate/gpui/0.2.2/source/examples/uniform_list.rs) y un [ejemplo de entrada de texto](https://docs.rs/crate/gpui/0.2.2/source/examples/input.rs). La inspección del paquete no encontró AccessKit ni un proveedor de UI Automation. El soporte AccessKit se incorporó al código de GPUI después de esta publicación. [PR upstream #56065](https://github.com/zed-industries/zed/pull/56065).

## Revisión candidata para el spike

El [commit `d62d34e7670e83f6972ce583a54530bab66e8d9e` de Zed v1.31.0](https://github.com/zed-industries/zed/commit/d62d34e7670e83f6972ce583a54530bab66e8d9e) permite revisar la implementación posterior a AccessKit. `gpui`, `gpui_platform` y `gpui_windows` declaran Apache-2.0 en sus manifiestos. `gpui_windows` incluye dependencias de AccessKit y de su adaptador Windows. El upstream fija Rust 1.100.0. [Manifiesto Windows](https://raw.githubusercontent.com/zed-industries/zed/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui_windows/Cargo.toml) · [Guía de accesibilidad en ese commit](https://raw.githubusercontent.com/zed-industries/zed/d62d34e7670e83f6972ce583a54530bab66e8d9e/crates/gpui/src/_accessibility.rs) · [Toolchain upstream](https://raw.githubusercontent.com/zed-industries/zed/v1.31.0/rust-toolchain.toml).

La resolución Windows x64 de esa revisión tiene 311 paquetes de registro y 15 de Git, con procedencia Git fijada en Zed y su dependencia `scap`. Todos declaran una expresión de licencia. El grafo incluye `accesskit 0.24.1` y `accesskit_windows 0.34.0`, ambos declarados MIT o Apache-2.0. Queda la auditoría transitiva de textos y avisos.

**PASS con Rust 1.100.1.** El ejecutable de prueba enlazó y abrió la ventana nativa. Windows UI Automation encontró el elemento solicitado con el nombre esperado y `ControlType.Text`. Este escenario cubre la exposición de ese elemento en el árbol. Quedan la cobertura semántica del prototipo, lector de pantalla, IME, DPI y rendimiento. [Probe reproducible](../../benchmarks/ui-accessibility/README.md).
