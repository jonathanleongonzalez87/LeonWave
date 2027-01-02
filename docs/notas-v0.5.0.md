## Novedades respecto a v0.4.5

### Sesiones largas (pensando en un largometraje)
- Audios de hasta 4 horas por archivo, sin cargarlos enteros en memoria. Los de más de 41 minutos se reproducen y montan en la Multipista, pero todavía no se pueden editar, procesar, guardar ni exportar.
- Las sesiones apuntan a tus archivos de audio, y se pueden recoger junto a la sesión.
- La Multipista pasa de 1024 a 32768 compases y reproduce las sesiones largas por tramos.

### Grabación
- Graba directo a disco, en varias pistas a la vez y en bucle con una toma por vuelta.
- Tomas con fecha, aviso de saturación y reconexión si se desconecta la salida de audio.

### Efectos nuevos
- Filtros y ecualización: Rechazo de Banda, EQ Gráfico (10, 20 y 30 bandas), Filtro Científico y Filtro FFT.
- Limpieza: reducción de ruido (con huella y adaptativa), clics, zumbido (DeHummer), siseo, reverberación y restauración automática.
- Eco y Retardo.

### A tener en cuenta
- Las sesiones nuevas que apuntan a archivos de audio no abren en versiones anteriores.
- Los efectos y la grabación tienen pruebas automáticas, pero aún no se han probado de oído, con grabaciones reales ni con una interfaz de audio.
- No se puede cambiar el tempo de una sesión.

El MP3 usa LAME (LGPL-3.0).
