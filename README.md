# LeonWave

Estación de trabajo de audio digital (DAW) de escritorio, escrita en **Rust + egui**. Es parte del ecosistema de marca Jonathan León, junto a LeonRadio.

![Pantalla de inicio](app/shots/splash.png)

## Qué tiene

- **Áreas divisibles y salas de trabajo** al estilo Blender: divide, intercambia, maximiza y cierra paneles; crea y guarda tus propias salas.
- **Edición de Onda** con regla de decibelios (dBFS) en cada canal, selección, zoom y marcadores.
- **Multipista** con cuadrícula de compás y pulso que sigue el **BPM de la sesión** (hoy 92 BPM) y se subdivide al acercar el zoom.
- **Mezclador** con faders, paneo, mute, solo y medidores.
- **Operadores con deshacer y rehacer**: botones, menús, atajos, consola y addons pasan por el mismo sistema.
- **Addons** con permisos, activación en caliente y aislamiento de fallos. Maduran por etapas: experimental → en pruebas → aprobado → núcleo.
- **Audio real** (reproducción por `cpal`). Abre **WAV, MP3, FLAC, OGG, M4A/AAC y AIFF**; guarda y exporta **WAV, FLAC y MP3** (256 kbps; codificador LAME, LGPL).
- **Edición de Onda es destructiva**: guarda directo en los archivos que abres (Ctrl+S, con confirmación). **Multipista** guarda sesiones `.lwx` (Ctrl+S).
- **Arrastrar y soltar** audio al Multipista: sobre una pista lo coloca ahí; debajo de las pistas crea una pista nueva.

| Edición de Onda | Multipista |
|---|---|
| ![Edición de Onda](app/shots/ws1.png) | ![Multipista](app/shots/ws2.png) |

| Mezcla | Pruebas y Scripting |
|---|---|
| ![Mezcla](app/shots/ws3.png) | ![Pruebas y Scripting](app/shots/ws4.png) |

## Cómo ejecutarlo

Descarga `leonwave.exe` desde [Releases](https://github.com/jonathanleongonzalez87/LeonWave/releases) (Windows), o compílalo:

```powershell
cd app
cargo run --release
```

Opciones: `--workspace <1..4>` abre directo en una sala, `--screenshot ruta.png` guarda una captura y sale, y `--splash` (junto con `--screenshot`) captura la pantalla de inicio.

Las pruebas del núcleo se corren con `cargo test`.

## Estado

Primera versión (v0.1.0). Todavía **no** hay:

- grabación desde el micrófono (el botón solo arma la grabación);
- procesamiento real del EQ, el compresor y la reducción de ruido (se encienden y apagan, sin cambiar el sonido);
- cambio de atajos de teclado desde la interfaz;
- aislamiento fuerte de addons de terceros (uno que entre en un bucle infinito no se puede frenar).

## Documentación

- [`app/ARCHITECTURE.md`](app/ARCHITECTURE.md): estructura, cómo se gradúa un addon, contrato de la API de addons, riesgos.
- [`app/MECHANICS.md`](app/MECHANICS.md) y [`app/mechanics.json`](app/mechanics.json): valores de comportamiento (normalizar, fundidos, ganancias) con su fuente o marcados como estimados.

## Marca y licencias

Isotipo, paleta y tipografías siguen el manual de marca Jonathan León: Space Grotesk (logotipo) e Inter (interfaz), ambas con licencia SIL OFL (ver `app/assets/fonts`).
