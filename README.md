# LeonWave

Estación de trabajo de audio digital (DAW) de escritorio, escrita en **Rust + egui**. Es parte del ecosistema de marca Jonathan León, junto a LeonRadio.

![Pantalla de inicio](app/shots/splash.png)

## Qué tiene

- **Áreas divisibles y salas de trabajo** al estilo Blender: divide, intercambia, maximiza y cierra paneles; crea y guarda tus propias salas. La sala activa **se guarda dentro de la sesión** y vuelve al abrirla.
- **Edición de Onda** con regla de decibelios (dBFS), selección, zoom y marcadores. Es destructiva: guarda directo en los archivos que abres.
- **Multipista** con cuadrícula de compás que sigue el BPM de la sesión, agrupar y mover varios clips, zoom como en un editor de video profesional, envolventes de volumen y paneo, cuchilla, atajo `S` para dividir y paleta de **32 colores por pista**.
- **Video en la línea de tiempo**: importa MP4/MOV, edición con cuchilla y reproducción en tiempo real.
- **Grabación**: metrónomo, cuenta previa, monitoreo, punch in/out, **canal de entrada por pista** (clic derecho en R) y **compensación de latencia de entrada**. Dispositivos de entrada y salida y tamaño de buffer a elegir.
- **Bastidor de Efectos con procesamiento real**, como una pila de modificadores: arranca vacío, **Agregar Efecto** suma el que haga falta desde submenús por categoría (el mismo puede ir varias veces), cada tarjeta se activa o se pone en bypass con su casilla, se sube, baja, duplica o quita, y en Edición de Onda **Aplicar** lo escribe en el archivo (selección o todo). Efectos: **puerta de ruido / expansor** (umbral, histéresis o ratio, rango, ataque, mantener y liberación), **EQ paramétrico de 7 bandas** (pasa altos y pasa bajos, estantes y tres campanas) con curva de respuesta, **compresor** (umbral, ratio, ataque, liberación, rodilla y compensación), **de-esser** en banda dividida o ancha (frecuencia, umbral, ratio y reducción máxima), y **limitador con lookahead** (techo, lookahead y liberación): nada de lo que sale de él pasa del techo. Puerta, compresor, de-esser y limitador tienen medidor de reducción de ganancia. La reproducción y la exportación usan la misma cadena, y los parámetros se deshacen.
- **Odeón**, escena acústica (sala y panel «Odeón», en el grupo Diseño sonoro junto a Kratos): ubica pistas en un espacio en metros, con un oyente y uno de 18 entornos (habitación, baño, iglesia, calle, bosque, automóvil…). La posición decide el paneo, la atenuación por distancia, la pérdida de agudos y el retardo de propagación; todas las fuentes comparten una reverberación FDN del entorno. Vistas Superior, Frontal, Lateral, 3D orbital y 4 vistas; el oyente se dibuja como una cámara de Blender y su posición y orientación se animan igual que la posición de las fuentes. Modos Simple y Avanzado, deshacer y sesiones. Mover una fuente en plena reproducción se oye al instante: la mezcla se rehace en segundo plano, primero alrededor del cabezal. Diseño: [docs/espacializacion.md](docs/espacializacion.md).
- **Cadenas de efectos por Clip, Pista y Master** en Multipista: el Bastidor muestra la cadena de lo seleccionado (el clip; si no hay, la pista; si no hay, el master), con pestañas para saltar a la pista o al master. Orden de la señal: efectos del clip → ganancia y fundidos del clip → efectos de la pista → volumen y paneo → efectos del master → fader master. La cadena de una pista suena con su botón **FX**.
- **Efectos y procesos por categorías** (Amplitud y compresión, Filtro y ecualizador, Tiempo y tono, Generar y las demás): los **efectos** van en la pila del bastidor y suenan en tiempo real; los **procesos** (Normalizar, Fundidos, Invertir, Generar tono…) solo están en Edición de Onda, en el menú **Efectos**, y escriben en el archivo. Las categorías que aún no tienen herramientas se ven apagadas con su Issue.
- **Medición de loudness** (LUFS, LRA y true peak) en el Bastidor de Efectos y **timecode SMPTE** en la regla y el contador, con ajuste magnético al cuadro.
- **Mezclador de consola**: faders con el color de la pista, marca de 0 dB, perillas de paneo con anillo luminoso, mute, solo, fase y FX.
- **Buses y envíos**: buses de submezcla y retornos de efectos (cada uno con su cadena, fader y paneo), salida de cada pista al master o a un bus, y envíos pre/post fader con su nivel, desde el Mezclador.
- **Kratos (diseño sonoro)**: suite de cinco módulos que trabaja con **tus propios sonidos** (una carpeta que eliges; nada se sintetiza):
  - **Olympus**: pads de rendimiento con nivel, pitch y mezcla de texturas, y AUTO PERFORM.
  - **Ares**: cuatro capas con desfases, recorte, loop, cabezal y mezcla enviada a la sesión.
  - **Hephaestus**: motor con RPM, marchas y cuatro canales de muestras.
  - **Proteus**: pad de morphing de cuatro esquinas, con **entrada dinámica** (el micrófono mueve el pad).
  - **Tartarus**: voz a criatura (Abyss Pitch, Cerberus Ring, Chaos Granular y Titan Trigger).
  - **Presets** por módulo, captura de lo que suena y botón **+ SESIÓN** para mandarlo a la Multipista.
- **Operadores con deshacer y rehacer**: botones, menús (con iconos), atajos, consola y addons pasan por el mismo sistema.
- **Addons** con permisos, activación en caliente y aislamiento de fallos. Maduran por etapas: experimental → en pruebas → aprobado → núcleo.
- **Audio real** (`cpal`). Abre **WAV, MP3, FLAC, OGG, M4A/AAC y AIFF**; guarda y exporta **WAV, FLAC y MP3** (256 kbps; codificador LAME, LGPL). Las sesiones se guardan como `.lwx`.

| Edición de Onda | Multipista |
|---|---|
| ![Edición de Onda](docs/img/sala1.png) | ![Multipista](docs/img/sala2.png) |

| Mezcla (consola) | Pruebas y Scripting |
|---|---|
| ![Mezcla](docs/img/sala3.png) | ![Pruebas y Scripting](docs/img/sala5.png) |

### Odeón (espacialización)

| 4 vistas (superior, frontal, lateral y 3D) | Vista 3D |
|---|---|
| ![Odeón en 4 vistas](docs/img/odeon.png) | ![Odeón en 3D](docs/img/odeon-3d.png) |

Cada pista puede ser una fuente en la sala; el oyente se dibuja como una cámara y su posición y orientación se animan con el cabezal.

### Kratos

| Olympus | Ares |
|---|---|
| ![Olympus](docs/img/kratos-olympus.png) | ![Ares](docs/img/kratos-ares.png) |

| Hephaestus | Proteus |
|---|---|
| ![Hephaestus](docs/img/kratos-hephaestus.png) | ![Proteus](docs/img/kratos-proteus.png) |

| Tartarus |
|---|
| ![Tartarus](docs/img/kratos-tartarus.png) |

Kratos lee los sonidos de una carpeta que eliges con el botón **Carpeta…**; la biblioteca de muestras **no** se distribuye con LeonWave. Los pantallazos se tomaron con un pack de efectos de uso libre.

## Cómo ejecutarlo

Descarga `leonwave.exe` desde [Releases](https://github.com/jonathanleongonzalez87/LeonWave/releases) (Windows), o compílalo:

```powershell
cd app
cargo run --release
```

Opciones:
- `--workspace <n>` abre directo en una sala (6 = Odeón).
- `--screenshot ruta.png` guarda una captura y sale; `--splash` (junto con `--screenshot`) captura la pantalla de inicio.
- `--op <operador> '<json>'` (repetible) ejecuta un operador al arrancar, p. ej. `--op core.odeon.make_source '{"track":101,"value":true}'`.
- `--vista-odeon <0..4>` elige la vista de los paneles Odeón: 0 superior, 1 frontal, 2 lateral, 3 3D, 4 las cuatro.

Las pruebas del núcleo se corren con `cargo test`.

## Estado

Versión v0.5.0. Todavía **no** hay:

- forma de cambiar el tempo de una sesión;
- cambio de atajos de teclado desde la interfaz;
- aislamiento fuerte de addons de terceros (uno que entre en un bucle infinito no se puede frenar);
- medición automática de la latencia de entrada (el valor se ajusta a mano).

## Documentación

- [`app/ARCHITECTURE.md`](app/ARCHITECTURE.md): estructura, cómo se gradúa un addon, contrato de la API de addons, riesgos.
- [`app/MECHANICS.md`](app/MECHANICS.md) y [`app/mechanics.json`](app/mechanics.json): valores de comportamiento (normalizar, fundidos, ganancias) con su fuente o marcados como estimados.

## Marca y licencias

Isotipo, paleta y tipografías siguen el manual de marca Jonathan León: Space Grotesk (logotipo) e Inter (interfaz), ambas con licencia SIL OFL (ver `app/assets/fonts`).
