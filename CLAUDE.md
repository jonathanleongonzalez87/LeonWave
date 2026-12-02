# LeonWave — reglas del proyecto

## Reglas de trabajo (definidas por el usuario)
- **Cada cambio = un Issue + un PR.** Primero se crea (o se identifica) el Issue en GitHub; el PR lo referencia con `Refs #N`. Una rama por cambio, nunca commits directos a `main`.
- **No cerrar Issues** sin que la persona lo diga explícitamente. Por eso el PR usa `Refs #N`, nunca `Closes`/`Fixes`/`Resolves`.
- **Responder siempre en español.**
- Merge a `main` y publicación de releases: los decide el usuario.

## Proyecto
- Rust + egui (eframe 0.31); el código está en `app/`. Repo: https://github.com/jonathanleongonzalez87/LeonWave
- Pruebas: `cd app && cargo test`. Compilar: `cargo build --release` (cerrar `leonwave.exe` antes si está abierto).
