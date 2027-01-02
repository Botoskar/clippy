# ClipEz

Grabador de repeticiones instantáneas para Windows, ultraliviano: graba siempre en segundo plano
(en RAM) y con una tecla (F9) guarda los últimos segundos como MP4. Todo el video pasa por la GPU
(DXGI Desktop Duplication → D3D11 NV12 → encoder H.264 por hardware de Media Foundation). Si la placa no
tiene encoder de video, usa el H.264 de Windows por procesador, hasta 1080p a 30 fps.

Descarga y novedades en [clpy.vercel.app](https://clpy.vercel.app). Las versiones se publican en
los [Releases](https://github.com/Botoskar/clippy/releases) de este repo, que es donde las busca
el actualizador automático.

## Compilar

```bash
cargo build --release
```

El exe queda en `target/release/ClipEz.exe`. Para publicar se sube como `ClipEz.exe`
(el actualizador busca ese nombre en el último release de `Botoskar/clippy`; si no está, acepta `Clippy.exe`).

Para probar mientras desarrollás, con los modos de prueba sin ventana (no van en el exe publicado).
Compila en segundos porque no usa LTO; queda en `target/fast/ClipEz.exe`:

```bash
cargo build --profile fast --features devtools
```

## Modos del mismo .exe

| Argumentos | Qué hace |
| --- | --- |
| (ninguno) / `--background` | Grabadora con ícono en la bandeja (`--background`: sin abrir la ventana, para el inicio con Windows). |
| `--settings` | Ventana principal / ajustes. |
| `--editor [archivo]` | Editor de clips. |
| `--apply-update <ruta>` | Lo usa el actualizador: reemplaza el exe instalado y lo vuelve a abrir. |

Solo con `--features devtools`:

| Argumentos | Qué hace |
| --- | --- |
| `--test <seg> <carpeta> [game\|desktop\|mic\|juegos\|cursor\|720\|1080\|1440]` | Graba, guarda un clip y sale (imprime el encoder y el juego detectado; `cursor` dibuja el cursor del mouse; un número elige la resolución del clip). Con la variable `CLIPPY_CPU_ENCODER=1`, codifica con el procesador como en una placa sin encoder; con `CLIPPY_TEST_LOST=<seg>`, a esos segundos se pierde la placa una vez, como en un reinicio del driver; con `CLIPPY_TEST_STALL=<seg>`, la captura se traba pasado ese tiempo. |
| `--test-fullscreen <ancho>x<alto> <seg> [alttab] [carga[=<pasadas>]]` | Un juego de mentira en pantalla completa exclusiva (cambia el modo de video, como una resolución estirada); con `alttab`, sale y vuelve cada 6 s; con `carga`, lleva la placa al 100 % como un juego sin límite de FPS. Corré una copia del exe con otro nombre para que cuente como juego. |
| `--test-mic` | Cuánto audio entrega cada micrófono en 3 s. |
| `--test-hotkeys` | Cada atajo global dispara su acción una sola vez, en el escritorio y con un juego de mentira adelante que toma el teclado (Raw Input con `RIDEV_NOHOTKEYS`, como Genshin Impact). Registra F24, Ctrl + Shift + F24 e Inicio, aprieta teclas y se queda con el foco unos 4 s. |
| `--test-download` | Descarga la versión publicada como el botón "Actualizar". |
| `--test-export`, `--test-frame`, `--test-strip`, `--test-session`, `--test-layout`, `--test-canvas`, `--test-ui`, `--test-copy`, `--test-drop` | Pruebas del editor (ver `src/editor/devtools.rs`; `--test-ui` hace clics, recuadros y atajos de mentira sobre la línea de tiempo, sin ventana). `--test-layout` revisa la geometría del encuadre (mover, escalar y recortar en el lienzo); `--test-canvas <clip>` arrastra el clip en la vista previa con un mouse de mentira (mover, handles, Esc/Enter y recorte). |
| `--test` o `--editor` con `CLIPPY_TEST_CRASH=<grabadora\|audio\|editor>[:memoria]` | El proceso se cierra en ese lugar (el hilo que graba, un hilo de audio o el editor al abrirse) por un pánico o, con `:memoria`, por quedarse sin memoria: para ver qué queda en `clippy.log`. |
| `--editor` con `CLIPPY_TEST_POINTER="move 80 400 5; down; move 90 160 20; up; text hola; wheel -40; shot a.bmp; dump; quit"` (y `--settings` con `CLIPPY_TEST_POINTER_AJUSTES`, mismo formato sin `dump`) | La ventana mueve el mouse, aprieta, escribe (`text`), gira la rueda (`wheel`), saca capturas y anota en `clippy.log` solo (el mouse y el teclado de verdad no cuentan): para probar arrastres y atajos sin tocarlos. |
| `tools\capturas.ps1 <carpeta_de_salida> [-Exe <ClipEz.exe>] [-Video <clip.mp4>] [-UiJson '<json>']` | Saca de una las capturas de las 6 páginas de Ajustes y las 3 vistas del editor con devtools, en una carpeta temporal propia; `-UiJson` escribe ese `ui.json` para la corrida. |
| `--settings` o `--editor` con `CLIPPY_TEST_WINDOW=<ancho>x<alto>` | La ventana se abre de ese tamaño y sin maximizar, para ver cómo queda angosta (`760x560` es la de ajustes más chica). |
| `--settings` con `CLIPPY_TEST_PAGE=<atajos\|general>`, `--editor` con `CLIPPY_TEST_TIMELINE` y `CLIPPY_TEST_DIALOG=<exportar\|ayuda\|recortar>` | Abre en esa página, con ese diálogo o recortando la imagen, para sacar capturas sin tocar el mouse. |

## Mapa del código

```
src/
  main.rs          elige el modo
  config.rs        config.json (grabación, audio, atajos globales, idioma)
  i18n.rs          idioma de la interfaz (español, inglés, portugués; "auto" sigue a Windows) y `tr!`
  log.rs           %APPDATA%\Clippy, clippy.log (también pánicos y falta de memoria) y marcas de tiempo
  mf.rs            Media Foundation y el formato de audio de toda la app (PCM 48 kHz estéreo, AAC)
  clipcache.rs     caché de forma de onda y fotogramas clave por clip (la escribe la grabadora, la lee el editor)
  app/             el proceso como app de Windows
    mode.rs        modos, argumentos, candados, títulos de ventana, mensajes a la bandeja
    tray.rs        bandeja, controla la grabadora
    hotkeys.rs     atajos globales: RegisterHotKey y, para los juegos que los bloquean, Raw Input
    update.rs      actualizaciones (una consulta por día a Releases, como mucho)
    status.rs      recorder.json: con qué graba y por qué no puede (lo lee la ventana principal)
    autostart.rs   inicio con Windows (HKCU\...\Run)
    keys.rs        nombres de teclas Win32
  record/          grabación
    recorder.rs    hilo de grabación: captura -> encoder -> buffer -> guardar
    game.rs        qué es "el juego" (ventana en pantalla completa), para video y audio
    cursor.rs      el cursor del mouse sobre la imagen del escritorio (en la GPU, antes de pasarla a NV12)
    capture.rs, convert.rs, encoder.rs, audio.rs, mux.rs, clock.rs
  settings/        ventana principal (mod.rs: estado; pages.rs: páginas)
  editor/          editor de clips (proceso aparte)
    mod.rs         ventana y bucle principal
    timeline.rs    pistas y piezas (video y audio unidos), imán, fundidos, deshacer
    playback.rs    reproducción: un reproductor por pieza que se ve o se oye, capas y fundidos
    export.rs      diálogo y trabajo de exportación
    panels.rs      barra de arriba y línea de tiempo (pistas, marcadores, clic derecho en un clip)
    browser.rs     panel de la biblioteca: elegir, carpetas, mover y mandar a la Papelera
    inspector.rs   panel del clip: imagen, velocidad y sonido
    preview.rs     vista previa: lienzo con su proporción y recorte de la imagen
    prefs.rs       editor.json (atajos, últimas opciones y carpeta de exportación, paneles, imán)
    session.rs     session.json: la edición en curso, que se guarda sola y vuelve al abrir el editor
    media.rs       exportar: copia sin recodificar o capas ubicadas y fundidas por GPU, velocidad, mezcla de audio
    stretch.rs     velocidad del sonido sin cambiar el tono (WSOLA), en la vista previa y al exportar
    shortcuts.rs, library.rs, player.rs, devtools.rs
  ui_kit/          estilo y widgets, ventanas nativas, íconos, sonidos
    watch.rs       despierta una ventana cuando algo cambia afuera (sin repintar en reposo)
```

## Archivos del usuario

Todo en `%APPDATA%\Clippy`: `config.json`, `editor.json`, `session.json`, `library.json`, `update.json`,
`clippy.log` y `cache\`.

## Publicar una versión

1. Subir la versión en `Cargo.toml`.
2. En GitHub → Actions → **Build** → *Run workflow*, con el tag (por ejemplo `v0.3.0`) y
   "Publicar el release" tildado. El workflow compila y sube `ClipEz.exe` y la licencia `OFL.txt` de la
   tipografía al release de este repo (si no existe, lo crea como borrador). Sin tildarlo, igual compila y
   deja el exe como artefacto descargable.
3. Escribir el texto del release para quien usa la app (ClipEz lo muestra como novedades: títulos `#`,
   viñetas `-` y párrafos, sin `**` ni comillas invertidas) y recién ahí publicarlo. Un release publicado
   sin texto no muestra novedades.

## Licencia

[GPL-3.0-or-later](LICENSE). Podés usar, estudiar, cambiar y redistribuir ClipEz; si distribuís una
versión modificada, tiene que ser con su código y bajo la misma licencia. El nombre "ClipEz" y su
ícono no se pueden usar para identificar versiones modificadas.

La interfaz usa **Plus Jakarta Sans** © The Plus Jakarta Sans Project Authors (Tokotype), bajo la
[SIL Open Font License 1.1](assets/fonts/OFL.txt). El texto completo de la licencia está en
`assets/fonts/OFL.txt` y se publica junto con cada release.
