# LeonWave — arquitectura

Stack: **Rust + eframe/egui** (modo inmediato). Se eligió sobre React/TS porque el mismo
binario hace audio real (cpal), dibuja miles de muestras por fotograma sin DOM y no hay
reconciliación de componentes: dividir o re-dibujar paneles no tiene costo de "re-render".

```
cargo build && cargo test          # compilar y 11 pruebas del núcleo
target/debug/leonwave              # abrir
leonwave --workspace 2             # abrir directo en la sala 2 (Multipista)
leonwave --video clip.mp4           # abrir con un video de referencia (requiere ffmpeg)
leonwave --screenshot shots/x.png  # 120 fotogramas, captura y salida
```

## 1. Árbol y comunicación

```
src/
├─ main.rs                 argumentos y ventana
├─ app.rs                  shell: barras, salas, transporte, DESPACHADOR de operadores
├─ api/mod.rs              CONTRATO público v1: Addon, Registrar, OperatorSpec, OpCx, Editor, EditorCx, Request
├─ core/                   modelo y servicios (sin UI)
│  ├─ project.rs           Project (≈ bpy.data): archivos, pistas, clips, mezcla, ext{namespace→datos}
│  ├─ context.rs           AppContext (≈ bpy.context): archivo activo, selección, cabezal, modo, herramienta
│  ├─ registry.rs          Registry: operadores, editores, paneles, ganchos, atajos, ALIAS, conflictos
│  ├─ history.rs           deshacer/rehacer por memento (Arc copy-on-write) con "coalesce"
│  ├─ events.rs            Event + EventLog (consola)
│  ├─ catalog.rs          Catálogo único de efectos (pila) y procesos (Edición de Onda) por categorías; arma «Agregar Efecto» y el menú Efectos
│  ├─ fx.rs               Bastidor como pila (catálogo «Agregar Efecto»): puerta/expansor, EQ (biquads), compresor, de-esser y limitador; `process_one` para «Aplicar»; cadenas de master, pista y clip (`FxTarget`, `process_chain_of`) en `dsp::mixdown_fx`
│  ├─ mix_worker.rs       Mezcla de Multipista en segundo plano: ventana del cabezal primero, luego la completa (Issue #129)
│  ├─ spatial/            Motor de Odeón, la escena acústica (Issue #125): modelo (mod.rs), entornos (env.rs), DSP y FDN (dsp.rs),
│  │                      motor que llama `dsp::mixdown_fx` (render.rs), sesión versionada (persist.rs)
│  ├─ dsp.rs, synth.rs, wav.rs, audio.rs, caches.rs, meters.rs
│  └─ modules/             módulos del NÚCLEO, escritos con la misma API que un addon
│     ├─ transport.rs      core.transport.*
│     ├─ wave.rs           core.wave.*   (destructivo)
│     ├─ multitrack.rs     core.mt.*     (no destructivo)
│     └─ odeon.rs          core.odeon.*  (Odeón: escena acústica; visores en editors/odeon_view.rs)
├─ editors/                editores del núcleo (core.editors.*): waveform, multitrack, mixer,
│                          effects, files, inspector, console, addons_ui (+ timeline util)
├─ workspaces/             Node (árbol de divisiones), Area, Workspace, presets, guardar/cargar
│  └─ layout.rs            dibujo del árbol, divisores, cabecera de área, aislamiento de pánicos
└─ addons/                 addons de la comunidad
   ├─ host.rs              catálogo, activar/desactivar, permisos, etapas, promover/revertir, recarga
   ├─ disk.rs              addons declarativos desde addons/<id>/manifest.json (macros + paneles)
   ├─ spectrum.rs          "Analizador Espectral" (aprobado → listo para promover)
   ├─ tones.rs             "Generador de Tonos" (en pruebas)
   └─ crash_lab.rs         "Laboratorio de Fallos" (experimental; demuestra aislamiento)
addons/limpieza_voz/manifest.json   addon de disco de ejemplo
```

Flujo de una acción (igual para UI nativa, menú, atajo, consola o addon):

```
Editor / menú / atajo / addon ──Request::Invoke{op, args, coalesce}──► cola
  despachador (app.rs::run):
    1. resolve(id) por alias      2. poll()            3. permiso project.write si es de addon
    4. before = project.clone()   5. catch_unwind(exec(OpCx))
    6. Ok → history.push (agrupado por coalesce) → log → Event::OpDone → ganchos
       Err → restaurar before, log, Event::OpFailed
       pánico → restaurar before, aislar y desactivar el addon dueño
```

Los editores **leen** `&Project`, **cambian** el contexto (selección, cabezal: no es deshacible,
como en un DAW real) y **piden** operadores. Nunca mutan el proyecto directamente.

### Estructuras clave
```rust
enum Node { Leaf(Area), Split { dir: Dir, ratio: f32, a: Box<Node>, b: Box<Node> } }
struct Area { id: u32, editor: String /* "core.editors.mixer" */, view: AreaView { zoom, scroll, tab } }
struct Workspace { name, mode: EditMode, root: Node, builtin: bool }
struct OpDef { id, label, category, owner: Owner, undoable, writes, shortcut, poll, exec }
enum Owner { Core(module), Addon(id) }
```
Un área guarda solo el **id** del editor: cambiar el tipo es cambiar un string; si el editor
desaparece (addon desactivado) el área muestra "Editor no disponible" con botón para reactivarlo.

## 2. Ciclo de vida de un addon

| Etapa | Qué significa | Cómo se avanza |
|---|---|---|
| Experimental | carpeta/manifiesto nuevo; se activa a mano concediendo permisos | «Pasar a pruebas» |
| En pruebas | se usa en áreas reales; se ven conflictos y fallos en el Gestor | «Aprobar» (exige: activo, sin fallos, sin conflictos) |
| Aprobado | listo para graduarse | «Promover a núcleo» |
| Núcleo | registrado como `core.<id>`, dueño `Owner::Core` | «Revertir a addon» (para probar) |

Promoción en caliente (`AddonHost::promote`):
1. desactiva (`unregister` + `remove_owner`), 2. reactiva con espacio `core.<id>` y dueño núcleo,
3. agrega alias `addon.<id>.X → core.<id>.X` (salas guardadas, macros de disco y atajos siguen
funcionando), 4. migra `project.ext["addon.<id>"]` → `["core.<id>"]` con `Addon::migrate()`
como **un paso de deshacer**. El estado queda en `%APPDATA%/LeonWave/addons.json`.

Promoción en el código fuente (cuando la comunidad aprueba): mover `src/addons/<id>.rs` a
`src/core/modules/<id>.rs`, sumarlo a `core_modules()` y declarar los alias viejos. La lógica no
se duplica: es el mismo `impl Addon`, solo cambia quién lo carga y su espacio de nombres.

## 3. Contrato de API (v1, `src/api/mod.rs`)

```rust
trait Addon {
    fn manifest(&self) -> AddonManifest;          // id, nombre, versión, api_version, permisos, etapa
    fn register(&self, r: &mut Registrar) -> Result<(), String>;
    fn unregister(&self, namespace: &str) {}      // limpieza propia
    fn migrate(&self, data: Value) -> Value { data } // al promover/revertir
}
impl Registrar {
    fn operator(OperatorSpec) -> Result<id>       // exige project.write si writes
    fn editor(local, label, Arc<dyn Editor>)      // nuevo tipo de área
    fn panel(local, label, space /* "efectos" | "inspector" */, draw)
    fn on_event(local, |&Event| -> Option<String>) // exige "events"
    fn namespace() / full_id()
}
op("id", "Etiqueta", |cx: &mut OpCx, args| ...).category(..).shortcut("Ctrl+Shift+T").poll(..).ui_only()
OpCx { project, ctx, call(id, args) }   // componer operadores en un solo paso de deshacer
EditorCx { project, ctx, view, registry, caches, invoke(), invoke_coalesced(), toast(), ext(ns) }
Event: OpDone, OpFailed, AddonEnabled/Disabled/Fault/Promoted, Workspace, Undo, Redo
Permission: project.read, project.write, ui.shortcuts, events
```
Registro **atómico**: si `register()` devuelve error o entra en pánico, se quita lo poco que
llegó a registrar. Desactivar quita todo lo del dueño. API distinta a v1 → no se carga.

Addons de disco (JSON): sin código ejecutable; `operators[].steps[]` encadena operadores
existentes y `panels[]` agrega botones. Ids validados (`[a-z0-9_]`), tamaño máximo 256 KB.

## 4. Prototipo — qué probar
- Dividir/unir/intercambiar/maximizar áreas con los íconos de su cabecera; arrastrar divisores;
  cambiar el editor de cualquier área en su selector.
- Salas: Edición de Onda, Multipista, Mezcla, Pruebas y Scripting (Ctrl+1…4); «+» crea una sala
  desde la actual, clic derecho renombra/duplica/elimina; Archivo › Guardar salas.
- Sala Pruebas y Scripting → Gestor de Addons: activar Laboratorio de Fallos (concede permisos),
  provocar un pánico (el addon se aísla, el resto sigue), ver el conflicto de atajo Espacio;
  aprobar Generador de Tonos; **Promover a núcleo** el Analizador Espectral y ver en la consola
  (pestaña Operadores) los alias `addon.spectrum.* -> core.spectrum.*`.
- Consola: `core.wave.amplify {"gain_db": -3}` o `addon.tones.generate {"freq": 1000}`.
- Editar `addons/limpieza_voz/manifest.json` y pulsar «Recargar carpeta».

## 5. Riesgos y trade-offs
| Riesgo | Mitigación actual | Límite / siguiente paso |
|---|---|---|
| Aislamiento de fallos | `catch_unwind` en editores, paneles, operadores y ganchos; el proyecto se restaura del snapshot y el addon se desactiva | Un bucle infinito o un `abort` no se atrapan: para código de terceros real, cargar addons como WASM (wasmtime con límite de combustible) o en proceso aparte |
| Seguridad | permisos explícitos; addons de disco sin código; ids validados | los addons compilados dentro del binario confían en su autor |
| Colisión de ids | espacio de nombres obligatorio `addon.<id>.*`; `id_taken` rechaza duplicados | — |
| Colisión de atajos | el núcleo se registra primero y gana; el conflicto queda visible en el Gestor y bloquea «Aprobar» | falta un editor de atajos para reasignar |
| Rendimiento al dividir/redibujar | egui no tiene árbol de componentes: el costo es lineal en lo visible. Formas de onda con caché de picos (256 muestras/bloque) y espectrograma en caché por versión | áreas con muchas pistas podrían virtualizar más |
| Memoria del deshacer | memento con `Arc`: solo se copian los canales modificados | ediciones grandes repetidas consumen RAM; límite 100 pasos |
| Migración de datos addon→núcleo | datos por espacio de nombres en `project.ext`, `migrate()` con versión de esquema y paso de deshacer | sin formato de sesión en disco todavía, la migración vive en memoria |
| Compatibilidad hacia atrás | alias `addon.X → core.X` y reversa al degradar | alias se acumulan: depurar en versiones mayores |

## 6. Decisión: video de referencia con ffmpeg externo (Issue #9)

**Decisión:** el video se decodifica con `ffmpeg`/`ffprobe` lanzados como **procesos externos**
(`src/core/video.rs`). No se enlaza libav ni libmpv.

| Opción | Resultado |
|---|---|
| A. ffmpeg como proceso (elegida) | Todos los códecs; sin enlazar código LGPL/GPL; un archivo malformado solo tumba el proceso hijo; el CI no necesita toolchain de C |
| B. libav enlazado (`ffmpeg-next`) | Mejor scrub, pero enlaza LGPL/GPL, compilación compleja en Windows y el archivo hostil corre dentro de LeonWave |
| C. libmpv embebido | mpv quiere ser el reloj maestro; el audio de LeonWave debe serlo |
| D. Rust puro | Sin ProRes/DNxHD/H.265 usables |

**Cómo funciona:** `ffprobe` lee tasa, tamaño y duración; `ffmpeg` entrega cuadros RGBA por una
tubería (reducidos a 960 px de ancho) que el editor «Video» sube a una textura. El **cabezal del
audio es el reloj maestro**: el video se pide en `cabezal − desfase`. En pausa se pide un cuadro
suelto por cuadro del cabezal; en reproducción, un flujo continuo que se reinicia si el cabezal salta.
Los videos pesados (más de 1280 px de ancho, ProRes, DNxHD, H.265…) generan un **proxy** 540p de
GOP corto en `%LOCALAPPDATA%\LeonWave\proxies` (nombre por hash de ruta+tamaño+fecha); el original
nunca se toca y los proxies no se borran solos.

**Seguridad:** argumentos siempre en array (sin shell); la ruta se canoniza, se exige extensión de
video y se rechazan rutas de red (UNC); `-protocol_whitelist file` impide protocolos de ffmpeg
(`http:`, `concat:`); `ffprobe` con tope de salida (1 MB) y de tiempo (10 s); los procesos hijos se matan al
soltar el flujo. El video se guarda en `ext["core.video"]` de la sesión (`{path, offset}`).

**Distribución:** ffmpeg no se incluye en el repositorio. LeonWave lo busca junto a `leonwave.exe` y
en el `PATH`; si falta, muestra cómo instalarlo (`winget install Gyan.FFmpeg`). Si se distribuye con el
instalador (Issue #36) hay que usar un build LGPL y acompañar su licencia.

**Pantalla completa:** botón o tecla F sobre el área de video (Esc sale): se ocultan las barras y la ventana pasa a pantalla completa. **Pendiente:** salida a segundo monitor (Issue #43); audio del video como medio de la sesión;
velocidad J-K-L con audio (hoy J/K/L mueve el cabezal en silencio); `ffprobe` corre en el hilo de la
interfaz al abrir un video (tope de 10 s); la caché de proxies no tiene límite de tamaño ni limpieza
(debe seguir el skill `borrado-seguro`); un MP4 que en realidad es una lista de reproducción podría
referenciar otros archivos locales (mitigado por `-protocol_whitelist file`, no eliminado).


### Video en la línea de tiempo (#44)
- `Project::video_clips` (pista de video, guardada en `.lwx` con `#[serde(default)]`, validada al abrir). `core.video.open` importa: ffprobe + `extract_audio` (ffmpeg, estéreo f32 a la tasa de sesión, tope de memoria y de tiempo) → medio + pista de audio nuevos, enlazados por `audio_clip`. `move_clip` mueve video y audio juntos. Miniaturas con ffmpeg en un hilo.
- Pendiente: recortar/dividir clips de video, ruta del video si se mueve/borra el archivo (hoy muestra error).
