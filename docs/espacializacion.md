# Odeón — panel de espacialización acústica: diseño

Estado: MVP implementado (Issue #125) (decisiones del usuario: varias pistas pueden ser fuente desde el MVP; la
posición reemplaza al paneo de la pista; sala y panel con nombre propio, «Odeón», en concordancia con Kratos). Base: `prompt_espacializacion_acustica.md`.
Objetivo: ubicar fuentes sonoras (pistas) en un espacio físico — posición, distancia, entorno — y
oír el resultado, sin depender solo de parámetros abstractos de efectos.

## 1. Lo que ya existe y se reutiliza

| Pieza | Dónde | Cómo sirve al panel |
|---|---|---|
| Editores acoplables por id | `editors/mod.rs` (`r.editor(...)`), `workspaces/` | El panel es un editor más: `core.editors.spatial`, se pone en cualquier área o en una sala propia. |
| Operadores con deshacer automático | `core/registry.rs`, `app.rs::run` (memento del `Project`) | Todo cambio de escena es un operador `core.odeon.*`; arrastrar usa `coalesce` (un solo paso de deshacer por arrastre). |
| Mezcla offline única | `dsp::mixdown_fx` | Reproducción y exportación usan la misma ruta → el resultado espacial es idéntico al exportar. |
| «Tiempo real» actual | `app.rs::sync_transport` | Con `mix_dirty`, la mezcla se vuelve a renderizar cada ≥ 150 ms durante la reproducción y se cambia el búfer sin cortar. Mover una fuente se oye así. **No hay callback de audio por bloques**; no se crea uno nuevo (regla del encargo: no introducir un segundo motor). |
| Cadenas de efectos | `core/fx.rs`, Issue #110 | La etapa espacial va después de la cadena de la pista. El FDN de reverberación queda disponible luego como efecto suelto (#116). |
| Envolventes (automatización) | `project::Env`, `modules/env.rs` | Nodos (tiempo, valor) con interpolación lineal. Se reutiliza para posición X/Y, envío a reverb, etc. |
| Sesiones `.lwx` | `core/session.rs` | DTO con `#[serde(default)]`: sesiones viejas abren sin escena. |
| Frecuencia de la sesión | `SESSION_RATE` = 48 kHz | Todo el DSP espacial corre a 48 kHz, con parámetros calculados desde `sr` (sirve para otras tasas). |
| Dibujo | `egui::Painter` | Las vistas ortográficas y la 3D (proyección en perspectiva propia) se dibujan con el painter, sin dependencias nuevas. |

**Restricciones que salen de la inspección**

- Cada cambio vuelve a renderizar toda la sesión. Hoy es barato; con reverberación por fuente
  crecería con (duración × fuentes). Por eso la reverberación es **un bus compartido por escena**
  (una sola instancia), no una por pista.
- No hay compensación de latencia que gestionar: todo es offline y alineado a la muestra. El retardo
  de propagación (343 m/s) se aplica de verdad (p. ej. 10 m ≈ 29 ms), con opción de desactivarlo.
- `Env` solo interpola lineal. Constante y suave requieren extender `Env` (fase 2).
- Salida estéreo (la mezcla es L/R). Binaural, 5.1/7.1 y Ambisonics dependen de #16.

## 2. Arquitectura

Interfaz, modelo y DSP separados: el editor solo lee el `Project` y pide operadores; el DSP solo
lee el modelo dentro de `mixdown_fx`.

| Componente del encargo | Archivo | Responsabilidad |
|---|---|---|
| Acoustic Environment, Preset Manager | `core/spatial/env.rs` | Entornos (dimensiones, RT60 por banda, absorción, apertura), presets de fábrica y de usuario. |
| Sound Source, Listener | `core/spatial/mod.rs` | Modelo: `Scene`, `Listener`, `Source` (en cada `Track`). Geometría derivada (distancia, azimut). |
| Distance Processor | `core/spatial/dsp.rs` | Atenuación por curva, absorción de agudos, retardo de propagación, paneo por azimut. |
| Reverb Engine | `core/spatial/reverb.rs` | FDN de 8 líneas con amortiguamiento por banda, pre-delay, ancho, modulación. |
| Reflection Engine | `core/spatial/reflect.rs` (fase 2) | Reflexiones tempranas por fuentes imagen (sala rectangular, 1.er orden). |
| Occlusion, Doppler | fase 2 | Oclusión por obstáculos; Doppler por línea de retardo variable (sin pitch-shift redundante). |
| Spatial Audio Engine | `core/spatial/render.rs` | Lo llama `mixdown_fx`: procesa cada fuente y el bus de reverberación de la escena. |
| Automation Controller | `Env` existente + `modules/odeon.rs` | Operadores `core.odeon.*` y envolventes de parámetros espaciales. |
| Scene View | `editors/odeon.rs`, `editors/odeon_view.rs` | Visores (Superior, Frontal, Lateral, 3D, 4 vistas), propiedades, barra de entorno. |

### Modelo de datos

```rust
// Project
pub spatial: Scene,                    // una escena por sesión en el MVP; varias en fase 2

pub struct Scene {
    pub enabled: bool,                 // bypass global
    pub env: Environment,              // entorno activo (copia editable del preset)
    pub listener: Listener,
    pub wet: f32,                      // Dry/Wet global de la reverberación, 0..1
    pub out_gain_db: f32,
}
pub struct Listener {
    pub pos: [f32; 3], pub yaw_deg: f32,   // metros, grados
    pub x_env: Env, pub y_env: Env,        // automatización de posición (Issue #131)
    pub yaw_env: Env,                      // y de orientación (grados «desenrollados»)
}

// Track
pub spatial: Option<Source>,           // None = la pista no es fuente (mezcla de siempre)

pub struct Source {
    pub pos: [f32; 3],                 // única verdad: distancia y azimut se DERIVAN de aquí
    pub gain_db: f32,
    pub yaw_deg: f32,                  // orientación (directividad en fase 2)
    pub spread: f32,                   // dispersión 0..1: ancho de la imagen
    pub send: f32,                     // cuánto va a la reverberación (multiplica al automático)
    pub x_env: Env, pub y_env: Env,    // automatización de posición
}

pub struct Environment {
    pub name: String,
    pub size: [f32; 3],                // m (ancho, largo, alto); 0 = abierto en ese eje
    pub rt60: [f32; 3],                // s en graves / medios / agudos
    pub predelay_ms: f32, pub diffusion: f32, pub density: f32,
    pub early: f32, pub late: f32,     // niveles de reflexiones tempranas y cola
    pub width: f32, pub modulation: f32,
    pub openness: f32,                 // 0 = cerrado, 1 = campo abierto
    pub curve: DistanceCurve,          // Física | Cine | Personalizada
    pub min_dist: f32, pub max_dist: f32,
    pub air_absorption: f32,           // exageración narrativa de la pérdida de agudos
}
```

### Flujo de la señal (por pista con `spatial = Some`)

```
efectos del clip → ganancia/fundidos del clip → efectos de la pista
  → ganancia de la fuente
  → distancia: retardo (343 m/s) → atenuación por curva → filtro de aire (agudos)
  → paneo por azimut relativo al oyente (potencia constante; reemplaza al paneo de la pista)
  → fader de la pista  ───────────────────────────────► suma (sonido directo)
  → envío a reverb = send × f(distancia, entorno) ──► bus de la escena → FDN (una vez) → suma
suma → efectos del master → fader master
```

- **Relación directo/reverberado:** el directo cae con la distancia y la cola casi no
  (campo difuso). Así la sensación de lejanía sale del modelo, sin un control abstracto.
- **Sin energía duplicada:** en el MVP solo hay FDN. Cuando lleguen reflexiones tempranas e IR (fase 2),
  el FDN solo modela la cola tardía y las IR reemplazan al FDN, no se suman.
- **Pistas sin fuente:** ruta idéntica a hoy, muestra a muestra (regla ya usada en #110).

### Curvas de distancia

| Curva | Ganancia relativa a `min_dist` |
|---|---|
| Física | `min_dist / d` (−6 dB por duplicar la distancia) |
| Cine | `(min_dist / d)^0.5` (−3 dB por duplicar): se entiende el diálogo lejos |
| Personalizada | `(min_dist / d)^k`, con `k` editable |

Siempre `d ≥ min_dist` (no hay ganancia infinita) y ganancia ≤ 0 dB.

### Panel (editor «Odeón», `core.editors.odeon`)

- **Barra superior:** entorno (presets), Simple/Avanzado, bypass, restablecer. A/B en fase 2.
- **Izquierda:** fuentes (pistas con espacialización), oyente, Solo/Mute de la pista, «Hacer fuente».
- **Centro:** visor en metros con selector de vista (se recuerda por área), Issue #127:
  - **Superior (X/Y), Frontal (X/Z) y Lateral (Y/Z):** cuadrícula, zoom (rueda), desplazamiento
    (botón derecho o central), doble clic encuadra sala, oyente y fuentes. Arrastrar cambia solo los
    dos ejes del plano: en Frontal y Lateral se edita la altura directamente.
  - **3D:** sala en alambre (piso; paredes y techo si es cerrada), ejes, oyente con su orientación,
    fuentes como esferas con línea y sombra al piso, trayectorias. Cámara orbital: botón derecho gira,
    central desplaza, rueda acerca, doble clic vuelve al encuadre. Arrastrar mueve sobre el plano
    horizontal a su altura; con Mayús, solo la altura. Lo que queda detrás de la cámara se recorta.
  - **4 vistas:** Superior, 3D, Frontal y Lateral a la vez, cada una con su propio encuadre.
  - **El oyente se dibuja como la cámara de Blender** (pirámide en alambre con el triángulo «arriba»)
    mirando hacia su orientación: desde arriba es un triángulo que apunta hacia donde mira; desde
    atrás (Frontal), la boca de la cámara. Issue #131.
  - **Oyente animado:** su posición X/Y y su orientación se automatizan como la posición de las
    fuentes («Fijar posición en el cabezal» guarda la pose completa; «Borrar automatización»; con
    nodos, mover o girar el oyente edita el nodo bajo el cabezal). Los nodos de orientación se guardan
    desenrollados: de 170° a −170° gira 20° pasando por 180°, por el camino corto. Su trayectoria se
    ve punteada. Distancia, azimut, retardo y aire se calculan contra el oyente en cada
    bloque de 32 muestras; sin automatización suena exactamente igual que antes.
  - Un arrastre es un paso de deshacer; cambiar de vista no cambia el sonido.
- **Derecha:** propiedades de lo seleccionado: X/Y/Z, distancia y azimut (de solo lectura, derivados),
  ganancia, envío, dispersión.
- **Abajo:** Dry/Wet, salida, RT60 efectivo.
- **Simple y Avanzado** muestran más o menos controles del **mismo** estado: cambiar de modo no cambia el sonido.

## 3. Plan por fases

### Fase 1 — MVP

Panel «Odeón» en una sala nueva del mismo nombre (y disponible como editor en cualquier área), oyente y
varias fuentes (cualquier pista), vista 2D, paneo, distancia y filtrado, reverberación FDN
compartida, 18 presets de entorno, Dry/Wet, persistencia, deshacer, automatización de posición X/Y.

**Criterios de aceptación (medidos en pruebas automáticas):**

| Escenario | Umbral |
|---|---|
| Bypass de la escena o pistas sin fuente | mezcla idéntica muestra a muestra a la de hoy |
| Voz que se aleja (1 → 2 → 4 m, curva física, sin reverb) | −6 dB por duplicar ± 0.5 dB |
| Retardo de propagación a 10 m | 29.15 ms ± 1 muestra |
| Absorción de aire | a 20 m, −3 dB a una frecuencia menor que a 2 m |
| Desplazamiento lateral (azimut 90° a la derecha) | canal izquierdo ≥ 30 dB por debajo del derecho |
| RT60 del FDN (presets 0.3 s, 1.2 s, 3 s) | ± 10 % del objetivo, medido con integración de Schroeder |
| Estabilidad | sin NaN ni infinitos; cola acotada con RT60 máximo y feedback al límite |
| Reproducción = exportación | mismo búfer |
| Sesión guardar/abrir; sesión vieja | escena intacta; sesión vieja abre sin fuentes |
| Deshacer | un arrastre = un paso |
| Simple ↔ Avanzado | salida idéntica |
| Rendimiento | renderizar 60 s con 4 fuentes, en release, en < 300 ms (se mide y se fija el número real) |

### Fase 2 — Espacialización avanzada

Varias escenas y entornos independientes; reflexiones tempranas (fuentes imagen) y materiales
por banda (coeficientes documentados como aproximación artística); convolución particionada con
IR en WAV (#29); directividad; oclusión con obstáculos simples; Doppler (#122); grabar trayectorias
arrastrando durante la reproducción; interpolación constante y suave en `Env`; A/B.

### Fase 3 — Simulación profesional

Zonas y transiciones con colas conservadas, puertas animables, difracción aproximada, binaural
(HRTF), surround y Ambisonics (#16), niveles Draft/Standard/High Quality.

## 4. Riesgos y decisiones

- **Coste de re-render:** si una sesión larga tarda en recalcular, se oirá con retraso al mover
  fuentes. Mitigación: bus de reverberación compartido; en fase 2, render por tramos alrededor del cabezal.
- **Paneo:** con fuente activa, el paneo de la pista se ignora (el azimut manda). El mezclador lo muestra
  deshabilitado para que no haya dos estados contradictorios.
- **Presets de entorno:** son aproximaciones artísticas (RT60 y tamaños típicos), no mediciones.
- **Relación con Issues existentes:** #116 (reverberación) reutiliza el FDN; #29 (convolución),
  #122 (Doppler) y #16 (multicanal) se cruzan con las fases 2 y 3.

## 5. Resultados del MVP (medidos)

| Criterio | Resultado |
|---|---|
| Bypass y pistas sin fuente | idéntico muestra a muestra |
| −6 dB por duplicar (física) / −3 dB (cine) | dentro de ± 0.5 dB |
| Retardo a 10 m | 29,15 ms ± 1 muestra |
| Lateral 90° | canal opuesto ≥ 30 dB por debajo |
| RT60 0.3 / 1.2 / 3.0 s | ≈ 0.28 / 1.16 / 2.91 s (−3 a −6 %), dentro de ± 10 % |
| Estabilidad (RT60 30 s, NaN e infinitos en la entrada, los 18 entornos) | sin NaN ni crecimiento |
| Rendimiento (60 s, 4 fuentes automatizadas, Iglesia, release) | ≈ 0,31 s (FDN ≈ 0,12 s); sin escena ≈ 0,04 s |

**Decisiones de implementación**
- La modulación de la cola va solo en 2 de las 8 líneas y con interpolación de Hermite: con las 8 y
  lectura lineal, el RT60 salía un 13 % corto (la lectura fraccional pierde agudos en cada vuelta).
- El índice circular del FDN usa capacidades en potencia de dos (máscara) y la geometría de las
  fuentes se calcula cada 32 muestras con rampas lineales.
- La reverberación se corta al final de la sesión (como el resto de la mezcla).
- El modo Simple/Avanzado es estado de la interfaz (no del proyecto): no puede cambiar el sonido.

**Pendiente (fuera del MVP):** presets de usuario (crear, duplicar, importar y exportar), efecto de
proximidad, EQ de la escena, A/B, y lo de las fases 2 y 3.
