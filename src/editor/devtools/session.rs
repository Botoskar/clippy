use std::path::{Path, PathBuf};
use std::time::Duration;

use eframe::egui;

use crate::editor::library;
use crate::editor::media::{self, Curve, Frame};
use super::secs;
use crate::editor::shell::View;
use crate::editor::timeline::{Piece, TrackKind, TrackRole, MAX_TRACKS};
use crate::editor::EditorApp;
/// La edición guardada en session.json, con un editor sin ventana (correr con `APPDATA` propio, porque la borra):
/// vuelve igual al reabrir, se guarda sola un rato después de cada cambio aunque el proceso muera, un clip abierto
/// con el editor se suma, "Nueva edición" se deshace, las piezas de un archivo que ya no está se sacan con aviso y
/// un JSON roto arranca vacío. Imprime cada paso; sale con 1 si alguno falla.
pub(super) fn test_session(clip: &Path) -> i32 {
    let ctx = egui::Context::default();
    #[cfg(feature = "devtools")]
    crate::ui_kit::theme::setup_style(&ctx);
    let open = |file: Option<PathBuf>| {
        let mut app = EditorApp::new(ctx.clone(), file);
        app.wait_scan();
        app.set_view(View::Edit);
        app
    };
    let edit = |app: &EditorApp| serde_json::to_string(&app.snapshot()).unwrap_or_default();
    let pieces = |app: &EditorApp| app.tracks.iter().flat_map(|t| t.clips.clone()).collect::<Vec<Piece>>();
    let file = crate::log::app_dir().join("session.json");
    let saved = || std::fs::read_to_string(&file).unwrap_or_default();
    let mut failed = 0;
    let mut check = |what: &str, ok: bool| {
        println!("{} {what}", if ok { "OK   " } else { "FALLA" });
        failed += !ok as i32;
    };
    let _ = std::fs::remove_file(&file);

    // Editar y cerrar: vuelve la misma edición, con el cursor y el zoom.
    let mut a = open(Some(clip.to_path_buf()));
    check("abrir con un clip lo pone en la línea", !pieces(&a).is_empty());
    a.seek(a.total() / 2);
    a.split();
    a.toggle_marker();
    a.set_ratio(Some((9, 16)));
    a.zoom = 3.0;
    check("un cambio no se escribe en el acto", saved().is_empty());
    a.save_session(); // al cerrar la ventana
    let (before, pos) = (edit(&a), a.pos());
    drop(a);
    let mut b = open(None);
    check("al reabrir vuelve la misma edición", edit(&b) == before);
    check("vuelven el cursor y el zoom", b.pos() == pos && b.zoom == 3.0);

    // Un cambio se guarda solo, SAVE_DELAY después; si el proceso muere ahí, no se pierde.
    let t = b.total();
    b.seek(t / 4);
    b.split();
    b.autosave();
    check("justo después del cambio todavía no escribe", !saved().contains(&edit(&b)));
    std::thread::sleep(crate::editor::session::SAVE_DELAY + Duration::from_millis(100));
    b.autosave();
    check("pasado el rato se guarda solo", saved().contains(&edit(&b)));

    // Con el botón del mouse apretado (arrastrando) no escribe aunque ya sea hora; al soltarlo, sí.
    let mouse = |down: bool| {
        let pos = egui::pos2(10.0, 10.0);
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::PointerMoved(pos));
        raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: down, modifiers: Default::default() });
        let _ = ctx.run(raw, |_| {});
    };
    mouse(true);
    b.toggle_marker();
    std::thread::sleep(crate::editor::session::SAVE_DELAY + Duration::from_millis(100));
    b.autosave();
    check("arrastrando no escribe", !saved().contains(&edit(&b)));
    mouse(false);
    b.autosave();
    check("al soltar se guarda", saved().contains(&edit(&b)));

    let (before, had) = (edit(&b), pieces(&b));
    drop(b); // sin guardar al cerrar: como si se matara el proceso
    let c = open(None);
    check("matando el proceso vuelve todo", edit(&c) == before);
    drop(c);

    // Abrir un clip con una edición en curso lo suma sin tocar lo que había.
    let mut d = open(Some(clip.to_path_buf()));
    let now = pieces(&d);
    check("un clip abierto se suma a la edición", now.len() > had.len() && had.iter().all(|p| now.contains(p)));

    // Nueva edición vacía la línea y se deshace.
    let before = edit(&d);
    d.new_edit();
    check("nueva edición vacía la línea", d.is_blank());
    d.undo();
    check("y se puede deshacer", edit(&d) == before);

    // Un archivo que ya no está: sus piezas se sacan y se avisa cuál.
    let gone = crate::log::app_dir().join("borrado.mp4");
    let _ = std::fs::copy(clip, &gone);
    d.add_to_timeline(&gone);
    let n = pieces(&d).len();
    d.save_session();
    drop(d);
    let mut removed = false;
    for _ in 0..20 {
        removed = std::fs::remove_file(&gone).is_ok();
        if removed {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    check("se borró el archivo de prueba", removed);
    let e = open(None);
    let msg = e.message.as_ref().map(|m| m.1.clone()).unwrap_or_default();
    println!("      aviso: {msg}");
    check("sus piezas se sacan", pieces(&e).len() == n - 2 && pieces(&e).iter().all(|p| p.path != gone));
    check("y el aviso dice de qué archivo", msg.contains("borrado.mp4"));
    drop(e);

    // Una sesión de la versión vieja (la cámara como overlay con tramos visibles) se migra a la pista de
    // cámara con piezas reales, con el corrimiento de la grabadora, y no se duplica al reabrir.
    // Línea limpia: si queda la sesión de arriba, par.mp4 queda al final y los tramos 0–5 s no lo cruzan.
    let _ = std::fs::remove_file(&file);
    let main = crate::log::app_dir().join("par.mp4");
    let camf = crate::log::app_dir().join("par.cam.mp4");
    std::fs::copy(clip, &main).unwrap();
    std::fs::copy(clip, &camf).unwrap();
    // La caché del .cam con el corrimiento que anota la grabadora (para el .cam de la copia y el del
    // clip original: la sesión restaurada apunta a ese).
    let write_cam_cache = |p: &Path| {
        let m = std::fs::metadata(p).unwrap();
        let cache = serde_json::json!({
            "v": 3,
            "size": m.len(),
            "modified": m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),
            "peak": "",
            "rms": "",
            "keyframes": [],
            "cam_src": 8283333i64,
        });
        std::fs::write(crate::clipcache::cache_file(p), cache.to_string()).unwrap();
    };
    write_cam_cache(&camf);
    if let Some(orig_cam) = media::cam_path(clip) {
        write_cam_cache(&orig_cam);
    }
    let mut g = open(None);
    let had_cam = g.cam_track().map(|ti| g.tracks[ti].clips.len()).unwrap_or(0);
    let had_total = g.total();
    g.add_to_timeline(&main);
    // Agregar un clip con su .cam al lado agrega a la pista de cámara una pieza alineada (la pista ya
    // existía de la sesión restaurada: se reutiliza, con su corrimiento).
    let auto: Vec<&Piece> = g.cam_track().map(|ti| g.tracks[ti].clips.iter().skip(had_cam).collect()).unwrap_or_default();
    check(
        "agregar un clip con .cam agrega su pieza de cámara",
        auto.len() == 1 && auto[0].start == had_total && auto[0].len > 0 && auto[0].src_in == 8283333 && g.cam_track().is_some_and(|ti| g.tracks[ti].hidden),
    );
    // Como lo guardaba la versión vieja: sin pista de cámara, con el overlay y sus tramos visibles. Dos
    // tramos sobre una pieza principal reordenada/recortada: cada cruce es una pieza, con el instante
    // de la línea corrido al archivo (como la sesión real del usuario).
    g.tracks.retain(|t| t.role != TrackRole::Camera);
    g.cam = Some(media::Overlay { corner: 2, size: 0.2, visible: vec![(0, secs("1")), (secs("2"), secs("5"))], ..media::Overlay::new() });
    g.save_session();
    drop(g);
    let mut h = open(None);
    let cam_pieces: Vec<Piece> = h.tracks.iter().filter(|t| t.role == TrackRole::Camera).flat_map(|t| t.clips.clone()).collect();
    for p in &cam_pieces {
        println!("      cámara: {:.2}-{:.2} s, archivo desde {:.3} s", p.start as f64 / 1e7, p.end() as f64 / 1e7, p.src_in as f64 / 1e7);
    }
    check("la sesión vieja migra a una pieza de cámara por tramo", cam_pieces.len() == 2);
    check(
        "con los tramos y el corrimiento bien",
        cam_pieces.len() == 2
            && cam_pieces[0].start == 0
            && cam_pieces[0].len == secs("1")
            && cam_pieces[0].src_in == 8283333
            && cam_pieces[1].start == secs("2")
            && cam_pieces[1].len == secs("3")
            && cam_pieces[1].src_in == secs("2") + 8283333,
    );
    check("y la pista de cámara se ve", h.cam_track().is_some_and(|ti| !h.tracks[ti].hidden));
    h.save_session();
    drop(h);
    let h2 = open(None);
    let n2 = h2.tracks.iter().filter(|t| t.role == TrackRole::Camera).flat_map(|t| t.clips.clone()).count();
    check("al reabrir no se duplica", n2 == 2);
    drop(h2);

    // Mostrar u ocultar la cámara en un tramo (el clic derecho): mostrar agrega piezas donde falta sin
    // tocar las que hay; ocultar las recorta; todo se deshace.
    let spans = |a: &EditorApp| -> Vec<(i64, i64)> {
        a.cam_track()
            .map(|ti| a.tracks[ti].clips.iter().map(|p| (p.start, p.end())).collect())
            .unwrap_or_default()
    };
    let mut k = open(None);
    check("la sesión migrada tiene sus dos piezas", spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5"))]);
    k.cam_show(secs("6"), secs("10"), true);
    check(
        "mostrarla en un tramo agrega una pieza donde falta",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("10"))],
    );
    k.cam_show(0, secs("3"), false);
    check(
        "ocultarla en un tramo recorta sus piezas",
        spans(&k) == vec![(secs("3"), secs("5")), (secs("6"), secs("10"))],
    );
    k.undo();
    check(
        "y se deshace",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("10"))],
    );
    // Ocultar un tramo no toca lo que está antes o después: la pieza de antes no se estira hasta el
    // tramo (el hueco queda), la de después conserva su id y su fundido de entrada, y la que pisa el
    // tramo se parte como al dividir.
    let ct = k.cam_track().unwrap();
    let at = k.tracks[ct].clips.iter().position(|p| p.start == secs("6")).unwrap();
    k.tracks[ct].clips[at].fade_in = secs("1");
    let (id_after, id_mid) = (k.tracks[ct].clips[at].id, k.tracks[ct].clips.iter().find(|p| p.start == secs("2")).unwrap().id);
    k.cam_show(secs("7"), secs("10"), false);
    check(
        "ocultar un tramo no estira la pieza de antes ni borra el hueco",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("7"))],
    );
    k.undo();
    k.cam_show(secs("3"), secs("4"), false);
    let after: Vec<(u64, i64)> = k.tracks[k.cam_track().unwrap()]
        .clips
        .iter()
        .filter(|p| p.start == secs("6"))
        .map(|p| (p.id, p.fade_in))
        .collect();
    let left: Vec<u64> = k.tracks[k.cam_track().unwrap()].clips.iter().filter(|p| p.start == secs("2")).map(|p| p.id).collect();
    check(
        "solo la pieza que pisa el tramo se parte; la de después conserva id y fundido",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("3")), (secs("4"), secs("5")), (secs("6"), secs("10"))]
            && after == vec![(id_after, secs("1"))]
            && left == vec![id_mid],
    );
    k.undo();
    check(
        "y también se deshace",
        spans(&k) == vec![(0, secs("1")), (secs("2"), secs("5")), (secs("6"), secs("10"))],
    );
    drop(k);

    // Resincronizar la cámara con el principal (la acción explícita): si ya está alineada, no cambia nada;
    // si sus piezas se descuadraron, las vuelve a alinear con el corrimiento de la grabadora. Y la pista
    // de cámara se nombra como pista de video con su rol ("Video 2 · Cámara").
    let mut r = open(None);
    let Some(ct) = r.cam_track() else { panic!("sin pista de cámara para la prueba") };
    check("la pista de cámara se nombra con su rol", r.track_name(ct).contains("·"));
    // Primera pasada: deja las piezas de cámara alineadas con los principales (la sesión puede traer
    // piezas de más de las pruebas anteriores). La segunda ya no tiene nada que cambiar.
    let (changed, approx) = r.cam_resync();
    check("la primera resincronización no queda aproximada", !approx);
    let mains: Vec<Piece> = r
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal)
        .flat_map(|t| t.clips.iter().cloned())
        .filter(|p| media::cam_path(&p.path).is_some())
        .collect();
    let expect: Vec<(i64, i64)> = mains.iter().map(|p| (p.start, p.end())).collect();
    let offs: Vec<i64> = mains.iter().map(|p| p.src_in + 8283333).collect();
    check(
        "resincronizar re-alinea con el principal (o no cambia nada si ya está)",
        !changed || (spans(&r) == expect && r.tracks[r.cam_track().unwrap()].clips.iter().map(|p| p.src_in).collect::<Vec<i64>>() == offs),
    );
    let before = edit(&r);
    let (changed, approx) = r.cam_resync();
    check("alineada, resincronizar no cambia nada", !changed && !approx && edit(&r) == before);
    let ct2 = r.cam_track().unwrap();
    r.tracks[ct2].clips.clear();
    let (changed, approx) = r.cam_resync();
    let srcs: Vec<i64> = r.tracks[ct2].clips.iter().map(|p| p.src_in).collect();
    check("resincronizar reconstruye las piezas del principal", changed && !approx && spans(&r) == expect);
    check("con el corrimiento que anotó la grabadora", srcs == offs);
    r.undo();
    drop(r);

    // Principales en dos pistas de video (pisan el mismo tramo): la comparación con lo que hay es de
    // multiconjunto, así que resincronizar dos veces seguidas deja la segunda sin cambios (idempotente).
    let mut m = open(None);
    m.cam_resync();
    m.add_track(TrackKind::Video);
    let vt2 = m.tracks.iter().position(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal && t.clips.is_empty()).unwrap();
    let pr = m.loader.probe(&main).unwrap();
    m.next_id += 1;
    m.tracks[vt2].clips.push(Piece {
        id: m.next_id,
        path: main.clone(),
        start: secs("2"),
        len: pr.duration.min(secs("8")),
        src_in: 0,
        speed: 1.0,
        gain: 1.0,
        muted: false,
        link: 0,
        fade_in: 0,
        fade_out: 0,
        curves: (Curve::Linear, Curve::Linear),
        frame: Frame::default(),
    });
    m.tracks[vt2].clips.sort_by_key(|p| p.start);
    let (changed, _) = m.cam_resync();
    check("resincronizar con principales en dos pistas alinea las dos", changed);
    let before = edit(&m);
    let (changed, approx) = m.cam_resync();
    check("y resincronizar de nuevo no cambia nada", !changed && !approx && edit(&m) == before);
    drop(m);

    // Sin pista de cámara, resincronizar (la acción manual del usuario) la crea a la vista; no como la
    // auto-detección de un clip nuevo, que nace oculta.
    let mut n = open(None);
    n.tracks.retain(|t| t.role != TrackRole::Camera);
    let (changed, _) = n.cam_resync();
    check(
        "resincronizar sin pista la crea y a la vista",
        changed && n.cam_track().is_some_and(|ti| !n.tracks[ti].hidden && !n.tracks[ti].clips.is_empty()),
    );
    drop(n);

    // Sin lugar para crear la pista de cámara (ya hay el máximo de pistas de video): resincronizar no
    // cambia nada, avisa el motivo y no anota un paso de deshacer vacío.
    let mut q = open(None);
    q.tracks.retain(|t| t.role != TrackRole::Camera);
    while q.count(TrackKind::Video) < MAX_TRACKS {
        q.add_track(TrackKind::Video);
    }
    q.undo.clear();
    let (changed, _) = q.cam_resync();
    let msg = q.message.as_ref().map(|m| m.1.clone()).unwrap_or_default();
    check(
        "sin lugar para la pista, resincronizar avisa y no cambia nada",
        !changed && msg.contains("lugar") && q.undo.is_empty(),
    );
    drop(q);

    // La biblioteca mueve y renombra el par (principal + .cam) junto: la cámara toma el nombre final del
    // principal (nunca un "Y.cam (2).mp4" que la biblioteca no entendería) y sus cachés van con ellos.
    let lib = crate::log::app_dir().join("par-lib");
    let _ = std::fs::remove_dir_all(&lib);
    std::fs::create_dir_all(lib.join("a")).unwrap();
    std::fs::create_dir_all(lib.join("b")).unwrap();
    let pa = lib.join("a").join("A.mp4");
    let ca = lib.join("a").join("A.cam.mp4");
    std::fs::copy(clip, &pa).unwrap();
    std::fs::copy(clip, &ca).unwrap();
    write_cam_cache(&ca);
    write_cam_cache(&pa);
    let (to, cam_to) = library::move_into(&pa, &lib.join("b")).unwrap();
    check(
        "mover lleva el par junto, con el nombre del destino",
        to == lib.join("b").join("A.mp4") && cam_to.as_ref() == Some(&lib.join("b").join("A.cam.mp4")),
    );
    check(
        "las cachés de los dos van con ellos",
        crate::clipcache::cache_file(&to).exists() && crate::clipcache::cache_file(cam_to.as_ref().unwrap()).exists(),
    );
    println!("      cachés: {to:?} {} cam {:?} {}", crate::clipcache::cache_file(&to).exists(), cam_to, crate::clipcache::cache_file(cam_to.as_ref().unwrap()).exists());
    let to2 = library::rename_cam_pair(&to, &lib.join("b").join("B.mp4")).unwrap();
    check(
        "renombrar al principal renombra a la cámara con él",
        to2 == lib.join("b").join("B.mp4") && library::cam_pair(&to2).exists() && !lib.join("b").join("A.cam.mp4").exists(),
    );
    // Con el nombre de cámara ocupado, el principal pasa a la variante libre siguiente en vez de dejar
    // un "B.cam (2).mp4" roto.
    let orphan = lib.join("b").join("C.cam.mp4");
    std::fs::copy(clip, &orphan).unwrap();
    let to3 = library::rename_cam_pair(&to2, &lib.join("b").join("C.mp4")).unwrap();
    check(
        "con la cámara ocupada, el principal toma la variante libre",
        to3 == lib.join("b").join("C (2).mp4") && library::cam_pair(&to3).exists(),
    );
    // Renombrar una carpeta migra también las cachés de los .cam que van adentro.
    let pd = lib.join("a").join("D.mp4");
    let cd = lib.join("a").join("D.cam.mp4");
    std::fs::copy(clip, &pd).unwrap();
    std::fs::copy(clip, &cd).unwrap();
    write_cam_cache(&cd);
    let moved = library::rename_folder(&lib.join("a"), &lib.join("a2")).unwrap();
    let mut names: Vec<String> = moved.iter().map(|(p, _)| p.file_name().unwrap_or_default().to_string_lossy().into_owned()).collect();
    names.sort();
    check(
        "renombrar la carpeta lleva videos y cámaras con sus cachés",
        names == vec!["D.cam.mp4".to_string(), "D.mp4".to_string()]
            && lib.join("a2").join("D.cam.mp4").exists()
            && crate::clipcache::cache_file(&lib.join("a2").join("D.cam.mp4")).exists(),
    );
    let _ = std::fs::remove_dir_all(&lib);

    // Posición y tamaño del encuadre (offset/escala del frame): viajan en session.json, un JSON viejo sin
    // esas claves las completa a los valores neutros, y el deshacer los trata como un solo cambio.
    let mut s = open(None);
    let Some(vt) = s.tracks.iter().position(|t| t.kind == TrackKind::Video && t.role == TrackRole::Normal && !t.clips.is_empty()) else { panic!("sin pieza de video para la prueba") };
    let id = s.tracks[vt].clips[0].id;
    s.select_only(id);
    s.edit_frame(|f| f.offset = [0.25, -0.125]);
    s.edit_frame(|f| f.scale = [1.5, 0.75]);
    s.save_session();
    let frames: Vec<(u64, [f32; 2], [f32; 2])> = s.tracks.iter().flat_map(|t| t.clips.iter()).map(|p| (p.id, p.frame.offset, p.frame.scale)).collect();
    drop(s);
    let r = open(None);
    check(
        "el encuadre viaja en session.json",
        r.tracks.iter().flat_map(|t| t.clips.iter()).all(|p| {
            frames.iter().filter(|(id2, _, _)| *id2 == p.id).all(|(_, o, sc)| (p.frame.offset[0] - o[0]).abs() < 1e-3 && (p.frame.offset[1] - o[1]).abs() < 1e-3 && (p.frame.scale[0] - sc[0]).abs() < 1e-3 && (p.frame.scale[1] - sc[1]).abs() < 1e-3)
        }),
    );
    // Como lo guardaba la versión vieja: sin "offset" ni "scale" en ningún frame. Reabrir los completa
    // a neutros sin perder piezas.
    let n3 = pieces(&r).len();
    let mut j: serde_json::Value = serde_json::from_str(&saved()).unwrap();
    fn sin_encuadre(v: &mut serde_json::Value) {
        match v {
            serde_json::Value::Object(m) => {
                m.remove("offset");
                m.remove("scale");
                for (_, x) in m.iter_mut() {
                    sin_encuadre(x);
                }
            }
            serde_json::Value::Array(a) => {
                for x in a {
                    sin_encuadre(x);
                }
            }
            _ => {}
        }
    }
    sin_encuadre(&mut j);
    std::fs::write(&file, j.to_string()).unwrap();
    drop(r);
    let r2 = open(None);
    check(
        "el JSON viejo vuelve con offset [0,0] y escala [1,1]",
        pieces(&r2).len() == n3
            && r2.tracks.iter().flat_map(|t| t.clips.iter()).all(|p| p.frame == Frame::default()),
    );
    // Deshacer con el encuadre: un edit_frame es un paso (undo lo restaura, redo lo re-aplica); los
    // escritos continuos (set_frame) no tocan deshacer hasta que record(before) anota un solo paso.
    let mut f = r2.find(id).map(|(ti, i)| r2.tracks[ti].clips[i].frame).unwrap_or_default();
    f.offset = [0.5, 0.0];
    let mut u = r2;
    u.select_only(id);
    let original = u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap();
    u.edit_frame(|fr| *fr = f);
    u.undo();
    let back = u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap();
    check("después de cambiar el encuadre, deshacer lo restaura", back == original);
    u.redo();
    let again = u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap();
    check("y rehícer lo re-aplica", again == f);
    let steps = u.undo.len();
    let mut f2 = f;
    f2.offset = [0.6, 0.0];
    for _ in 0..5 {
        u.set_frame(id, f2);
    }
    check("los escritos continuos no tocan deshacer", u.undo.len() == steps && u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap() == f2);
    let before = u.snapshot();
    let mut f3 = f2;
    f3.offset = [0.7, 0.0];
    u.set_frame(id, f3);
    u.record(before);
    check("record(before) anota un solo paso", u.undo.len() == steps + 1);
    u.undo();
    check("y deshacer lo devuelve al antes", u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame).unwrap() == f2);
    // Resets: centrar, tamaño 1× y restablecer la imagen, cada uno un paso de deshacer.
    let mut f4 = f2;
    f4.offset = [0.3, 0.2];
    f4.scale = [2.0, 2.0];
    u.set_frame(id, f4);
    u.record(u.snapshot());
    u.edit_frame(|fr| fr.offset = [0.0, 0.0]);
    check(
        "centrar deja el offset en [0,0] y suma un paso",
        u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame.offset) == Some([0.0, 0.0]) && u.undo.len() == steps + 2,
    );
    u.edit_frame(|fr| fr.scale = [1.0, 1.0]);
    check(
        "tamaño 1× deja la escala en [1,1] y suma un paso",
        u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame.scale) == Some([1.0, 1.0]) && u.undo.len() == steps + 3,
    );
    u.edit_frame(|fr| *fr = Frame::default());
    check("restablecer la imagen deja el frame default", u.find(id).map(|(ti, i)| u.tracks[ti].clips[i].frame) == Some(Frame::default()));
    drop(u);
    // La pista de cámara: su frame no se toca ni por set_frame ni por edit_frame con ella elegida, ni
    // suman deshacer.
    let mut k = open(None);
    let cam_id = k.tracks.iter().filter(|t| t.role == TrackRole::Camera).flat_map(|t| t.clips.iter()).next().map(|p| p.id);
    let Some(cam_id) = cam_id else { panic!("sin pieza de cámara para la prueba") };
    let cam_before = k.find(cam_id).map(|(ti, i)| k.tracks[ti].clips[i].frame).unwrap();
    let steps = k.undo.len();
    k.set_frame(cam_id, Frame { offset: [0.25, 0.0], scale: [2.0, 2.0], ..Frame::default() });
    check(
        "set_frame no toca la pieza de cámara",
        k.find(cam_id).map(|(ti, i)| k.tracks[ti].clips[i].frame) == Some(cam_before) && k.undo.len() == steps,
    );
    k.select_only(cam_id);
    k.edit_frame(|fr| fr.offset = [0.25, 0.0]);
    check(
        "edit_frame con la cámara elegida no toca nada",
        k.find(cam_id).map(|(ti, i)| k.tracks[ti].clips[i].frame) == Some(cam_before) && k.undo.len() == steps,
    );
    drop(k);

    // El encuadre de la caja de la cámara (corrida, escala y recorte): viaja en session.json, un JSON viejo
    // sin esas claves las completa a neutros, y set_cam / los escritos continuos anotan deshacer.
    let mut s = open(None);
    s.set_cam(|o| {
        o.offset = [0.1, -0.05];
        o.scale = [1.5, 0.8];
        o.crop = [0.1, 0.1, 0.9, 0.9];
    });
    s.save_session();
    let cam1 = s.cam.clone();
    drop(s);
    let r = open(None);
    check("el encuadre de la cámara viaja en session.json", r.cam == cam1 && r.cam.is_some());
    // Como lo guardaba la versión vieja: sin offset/scale/crop SOLO en la caja de la cámara.
    let mut j: serde_json::Value = serde_json::from_str(&saved()).unwrap();
    if let Some(c) = j.get_mut("timeline").and_then(|t| t.get_mut("cam")).and_then(|c| c.as_object_mut()) {
        c.remove("offset");
        c.remove("scale");
        c.remove("crop");
    }
    std::fs::write(&file, j.to_string()).unwrap();
    drop(r);
    let mut r2 = open(None);
    check(
        "el JSON viejo de la cámara vuelve con neutros",
        r2.cam.as_ref().is_some_and(|o| o.corner == 2 && o.size == 0.2 && o.offset == [0.0, 0.0] && o.scale == [1.0, 1.0] && o.crop == [0.0, 0.0, 1.0, 1.0]),
    );
    let steps = r2.undo.len();
    r2.set_cam(|o| o.offset = [0.25, 0.0]);
    check("set_cam anota un solo paso", r2.undo.len() == steps + 1);
    r2.undo();
    check("y deshacer la caja", r2.cam.as_ref().is_some_and(|o| o.offset == [0.0, 0.0]));
    let mut ov = r2.cam.clone().unwrap_or_default();
    ov.offset = [0.5, 0.0];
    let before = r2.snapshot();
    r2.set_cam_raw(ov.clone());
    r2.record(before);
    check("los escritos continuos no tocan deshacer hasta record", r2.undo.len() == steps + 1 && r2.cam.as_ref() == Some(&ov));
    r2.undo();
    check("y deshacer la escritura continua", r2.cam.as_ref().is_some_and(|o| o.offset == [0.0, 0.0]));
    drop(r2);
    // Resincronizar re-alinea las piezas y no toca la caja de la cámara con su encuadre.
    let mut m = open(None);
    m.set_cam(|o| {
        o.offset = [0.1, 0.02];
        o.crop = [0.2, 0.2, 0.8, 0.8];
    });
    let caja = m.cam.clone();
    let _ = m.cam_resync();
    check("resincronizar conserva la caja de la cámara", m.cam == caja && m.cam.is_some());
    drop(m);

    // Un JSON roto: arranca vacío y lo anota en clippy.log.
    let _ = std::fs::write(&file, "{roto");
    let f = open(None);
    let log = std::fs::read_to_string(crate::log::app_dir().join("clippy.log")).unwrap_or_default();
    check("con el JSON roto arranca vacío", f.is_empty() && f.message.is_none());
    check("y lo anota en clippy.log", log.contains("session.json no se entiende"));
    failed.min(1)
}
