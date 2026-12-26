# LeonWave — hoja de mecánicas

Valores que usa el código, con su origen. El «software de referencia» es un editor de
audio profesional comercial: su programa principal está comprimido y no se pudo analizar,
pero sus efectos son plugins separados sin comprimir, y de ahí salen las fórmulas de amplitud.
Todo lo marcado **estimado** se buscó en el código y no apareció.

## Forma de los plugins del software de referencia (base de la API de addons)
| Hecho | Origen |
|---|---|
| Cada efecto es una biblioteca con 5 entradas: consultar, iniciar, configurar, procesar y liberar | exportaciones de su plugin de amplitud |
| La consulta llena categoría ("Amplitude"), nombre ("Normalize") y firma de parámetros ("iiddi") | entrada de consulta, 0x23012b0 |
| El inicio fija valores por defecto: objetivo 1.0 (100 %), "L/R por igual" activo | entrada de inicio, 0x2301360 |

LeonWave: `manifest()` ≈ consultar, `register()` ≈ iniciar + configurar, `exec` ≈ procesar,
`unregister()` ≈ liberar (ver `src/api/mod.rs`).

## Amplitud
| Valor | Número | Origen |
|---|---|---|
| dB → lineal | `exp(dB · ln10/20)`, ln10/20 = 0.1151292546 | constante en 0x23030c0 del plugin de normalizar |
| Normalizar: pico mínimo | 1e-6 | 0x2303110 (plugin de normalizar) |
| Normalizar: no hace nada si \|ganancia−1\| < | 1e-5 | 0x2303108 (plugin de normalizar) |
| Normalizar: % → fracción | × 0.01 | 0x2303118 (plugin de normalizar) |
| Normalizar: bloque de proceso | 65 536 muestras (0x10000) | entrada de proceso, 0x2301a70 |
| Normalizar: ambos canales con la misma ganancia | sí | entrada de inicio, 0x2301360 (+0x16 = 1) |
| Normalizar: objetivo por defecto en LeonWave | −1.0 dBFS | diseño HTML del usuario (el software de referencia usa 100 % = 0 dBFS) |
| Fundido de entrada | lineal 0 % → 100 % | preset "Fade In,3,0,0,100,100" del plugin de amplificar |
| Fundido de salida | lineal 100 % → 0 % | preset "Fade Out,3,100,100,0,0" del plugin de amplificar |
| Amplificar por defecto | +3 dB = 141.254 % | preset "3dB Boost" del plugin de amplificar |
| Paneo | potencia constante, −3 dB al centro (70.79 %) | inferido del preset "Pan Left 3dB" = 70.7946 % del plugin de amplificar (**estimado** como ley del mezclador) |

## Mezcla y multipista
| Valor | Número | Origen |
|---|---|---|
| Ley del fader | ganancia = (pos/0.8)³; 0.8 = 0 dB; tope ≈ +5.8 dB | **estimado** (el programa principal de referencia está comprimido) |
| Escala de vúmetros | −48 … +6 dB | diseño HTML (escala del master) |
| Caída de vúmetros | 24 dB/s | **estimado** |
| Tempo / compases de la sesión demo | 92 BPM, 16 compases (41.74 s) | diseño HTML |
| Ajuste magnético | 1/32 de la sesión (medio compás) | HTML `startDraggingClip` |
| Margen para dividir un clip | 2 % de la sesión | HTML `splitClipAtPlayhead` |
| Pasos de paneo al hacer clic | 0, −35, 35, −75, 75 | HTML `cycleTrackPan` |
| Fundido no destructivo de clip por defecto | 1.0 s | **estimado** |

## Edición, vista y transporte
| Valor | Número | Origen |
|---|---|---|
| Frecuencia de la sesión | 48 000 Hz | diseño HTML ("48.0 kHz · 24-bit") |
| Exportación WAV | PCM 24 bits | diseño HTML |
| Pasos de deshacer | 100 | **estimado** (HTML guardaba 15) |
| Zoom | 1× a 512×, paso ×1.25 | **estimado** (HTML: 1× a 4×) |
| Aviso flotante | 2.4 s | HTML `showToast` |
| Caché de picos | bloques de 256 muestras | **estimado** |
| FFT del espectro | 1024 por defecto (512/1024/2048), ventana de Hann | **estimado** |
| Colores del espectrograma | >0.45 naranja, >0.2 bronce, >0.05 bronce oscuro | HTML `drawSpectrumView` |
| Generador de tonos | 440 Hz, −6 dB, 2 s | **estimado** (inspirado en su generador de tonos) |
| Atajos | Espacio reproducir, Ctrl+Z / Ctrl+Shift+Z, T/V/R herramientas, S ajuste, L bucle, Shift+R grabar, M marcador, Supr borrar, Ctrl+K dividir, Ctrl+1…6 salas, Ctrl+Espacio maximizar | HTML (Espacio, T, V, R, S, L, Shift+R); resto **estimado** |

## Bastidor de efectos (Issue #4)
| Valor | Número | Origen |
|---|---|---|
| Lugar de la cadena | master: después de las pistas y antes del fader master y la ganancia de salida; pista: antes de su volumen, fase y paneo; clip: sobre su audio, antes de su ganancia, fundidos y envolventes | diseño (Issue #110) |
| Cadena de pista y botón FX | la cadena de una pista suena solo con su botón FX encendido; agregarle un efecto lo enciende | diseño (Issue #110) |
| Paneo con cadena de pista activa | el paneo del clip se aplica como balance (centro = sin cambio) antes de la cadena y el de la pista después; sin cadena activa la mezcla es idéntica a la de antes | diseño (verificado en pruebas) |
| Qué cadena muestra el Bastidor | Multipista: el clip seleccionado; si no hay, la pista; si no hay, el master (pestañas Clip · Pista · Master); al cambiar la selección vuelve a seguirla. Edición de Onda: siempre el master | diseño (Issue #110) |
| Pila del bastidor | arranca vacía (la demo trae EQ y compresor); «Agregar Efecto» pone el efecto encendido al final; se procesa de arriba hacia abajo, el limitador también; hasta 16 efectos; el mismo efecto puede ir varias veces («Compresor 2») | diseño (Issue #109) |
| «Aplicar» (Edición de Onda) | escribe un solo efecto en el archivo, sobre la selección o todo, y lo quita de la pila; avisa si había efectos encendidos antes; un paso de deshacer | diseño (Issue #109) |
| Pre-roll de «Aplicar» | 0.5 s antes de la selección se procesan (no se escriben) para que filtros y detectores lleguen asentados | **estimado** |
| Filtros del EQ | biquads de 2.º orden, fórmulas del «Audio EQ Cookbook» (R. Bristow-Johnson) | referencia pública |
| Bandas del EQ | HP 80 Hz (apagado), estante grave 120 Hz, campanas 400 Hz / 1.2 kHz / 3.2 kHz, estante agudo 8 kHz, LP 18 kHz (apagado) | **estimado** |
| Rangos del EQ | 20 Hz a 20 kHz, ±18 dB, Q 0.1 a 18; HP/LP y estantes con Q de Butterworth (0.707) | **estimado** |
| Realce de la demo | +2.5 dB @ 3.2 kHz | texto del bastidor del diseño HTML |
| Compresor de la demo | 4:1, umbral −16 dB | texto del bastidor del diseño HTML |
| Ataque / liberación / rodilla por defecto | 10 ms / 120 ms / 6 dB | **estimado** |
| Detector del compresor | pico enlazado en estéreo, envolvente en dB; ataque y liberación = constante de tiempo (63 %) | diseño (verificado en pruebas) |
| Fundido al cambiar el buffer en plena reproducción | 20 ms, ganancias complementarias | **estimado** |
| Medidor de reducción | un valor máximo cada 480 muestras (10 ms a 48 kHz), escala 0 a 24 dB | **estimado** |
| Limitador por defecto | techo −1.0 dBFS, lookahead 5 ms, liberación 100 ms | **estimado** |
| Rangos del limitador | techo −24 a 0 dBFS, lookahead 0.5 a 20 ms, liberación 5 a 2000 ms | **estimado** |
| Limitador: forma de la reducción | mínimo de las próximas L muestras y media móvil de L (rampa lineal); techo exacto por muestra (pico de muestra, no true peak) | diseño (verificado en pruebas) |
| Puerta por defecto | umbral −50 dB, histéresis 4 dB, rango 40 dB, ataque 1 ms, mantener 50 ms, liberación 100 ms | **estimado** |
| Rangos de la puerta | umbral −80 a 0 dB, histéresis 0 a 12 dB, rango 0 a 80 dB, ratio del expansor 1:1 a 1:10, ataque 0.05 a 50 ms, mantener 0 a 500 ms, liberación 5 a 2000 ms | **estimado** |
| Detector de la puerta | pico máximo de las últimas `mantener` + 1 muestras; no cierra hasta tener una ventana completa | diseño (verificado en pruebas) |
| Expansor | atenuación = (umbral − nivel) · (ratio − 1) dB, con tope en el rango | diseño (verificado en pruebas) |
| De-esser por defecto | banda dividida, 6 kHz, umbral −30 dB, 4:1, reducción máx. 10 dB, ataque 1 ms, liberación 60 ms | **estimado** |
| Rangos del de-esser | 2 a 12 kHz, umbral −60 a 0 dB, ratio 1 a 20, reducción máx. 0 a 24 dB, ataque 0.1 a 20 ms, liberación 10 a 500 ms | **estimado** |
| Detector del de-esser | pico de muestra tras un pasa altos de 2.º orden (Butterworth) en la frecuencia; mide hasta ~0.5 dB menos que el pico real en agudos muy altos | diseño (verificado en pruebas) |
| Banda dividida | estante agudo dinámico en la frecuencia (Q 0.707) con ganancia −reducción: nunca baja más que el tope y con 0 dB es transparente | diseño (verificado en pruebas) |
| Efecto y proceso | efecto: va en la pila y suena en tiempo real en cualquier sala; proceso: solo Edición de Onda, escribe en el archivo (selección o todo) | diseño (Issue #112) |
| Categorías | 11, en este orden: Amplitud y compresión, Retardo y eco, Diagnóstico, Filtro y ecualizador, Modulación, Reducción de ruido / Restauración, Reverberación, Especiales, Imagen estéreo, Tiempo y tono, Generar; Diagnóstico y Generar son solo procesos | diseño (Issue #112) |
| Procesos de addons | un operador de addon cuya categoría se llame como una del catálogo aparece en esa categoría del menú Efectos (ej.: Generar tono → Generar) | diseño (Issue #112) |
| Cambios en plena reproducción (Multipista) | se mezclan en un hilo aparte: primero una ventana alrededor del cabezal (pre-roll = RT60 mayor, 0,5–4 s; 2 s por delante; ~20 ms) empalmada en lo que suena, después la sesión completa (igual a la exportación); ambas con el fundido de 20 ms; el último pedido gana | diseño (Issue #129) |
| Odeón (escena acústica): dónde actúa | en cada pista que es fuente, después de su cadena de efectos: retardo de propagación → atenuación por distancia → filtro de aire → paneo por azimut (reemplaza al paneo de la pista) → fader; el envío a reverberación sale tras el retardo y antes de la atenuación | diseño (Issue #125) |
| Reverberación de la escena | UNA para todas las fuentes (bus compartido): FDN de 8 líneas, matriz de Householder, RT60 en graves/medios/agudos (< 250 Hz, > 4 kHz), pre-delay, difusión, amplitud y modulación en 2 de 8 líneas | diseño (RT60 ± 10 % verificado en pruebas) |
| Curvas de distancia | Física (mín/d), −6 dB por duplicar; Cine (mín/d)^0.5, −3 dB; Personalizada (mín/d)^k. Nunca sube más allá de la distancia mínima ni baja más allá de la máxima | diseño (verificado en pruebas) |
| Aire | corte ≈ 20 kHz · e^(−aire·d/30) (≈ 10 kHz a 20 m con aire = 1), transparente a la distancia mínima | aproximación perceptual |
| Retardo de propagación | 343 m/s (aire a 20 °C): 10 m = 29,15 ms; se puede apagar | física (verificado en pruebas) |
| Dry/Wet de la escena | 0 = solo directo, 50 % = directo y reverberación completos, 100 % = solo reverberación | diseño |
| Entornos de fábrica | 18 presets con tamaño, RT60 por banda, pre-delay, difusión, amplitud y apertura: aproximaciones artísticas, no mediciones | diseño (Issue #125) |
| Escena en bypass o pista sin fuente | la mezcla es idéntica muestra a muestra a la de sin escena | diseño (verificado en pruebas) |
| Delante y detrás | en estéreo suenan igual (el paneo sigue al seno del azimut); binaural en fase 3 | limitación conocida |
