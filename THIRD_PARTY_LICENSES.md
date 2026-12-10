# Licencias de terceros

LeonWave usa bibliotecas de código abierto. Las licencias de todas las dependencias se pueden listar con:

```
cd app
cargo metadata --format-version 1
```

Casi todas son MIT o Apache-2.0 (o ambas). Las que exigen atención al distribuir el programa:

| Biblioteca | Licencia | Uso | Qué implica |
|---|---|---|---|
| `mp3lame-encoder` / `mp3lame-sys` (LAME) | **LGPL-3.0** | Guardar y exportar MP3 | Se enlaza dentro del ejecutable. Al distribuir `leonwave.exe` hay que: indicar que usa LAME y su licencia, ofrecer el código fuente de LeonWave o los medios para volver a enlazarlo con otra versión de LAME, y no impedir esa sustitución. Pendiente de resolver antes de una distribución amplia (por ejemplo enlazar LAME de forma dinámica). |
| `symphonia` (y subcrates) | MPL-2.0 | Abrir MP3, FLAC, OGG, M4A/AAC, AIFF | Los archivos de Symphonia que se modifiquen deben publicarse bajo MPL-2.0. Usarla sin modificar no impone más. |
| `flacenc` | Apache-2.0 | Guardar FLAC | Conservar el aviso de licencia. |
| Fuentes Space Grotesk e Inter | SIL OFL-1.1 | Interfaz | Conservar la licencia de las fuentes. |

Este proyecto aún no declara una licencia propia: es una decisión del responsable (ver el issue de licencias).
