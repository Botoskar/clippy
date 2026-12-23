use std::path::PathBuf;

use crate::editor::media::{self, Clip, Edit, Frame, Sizing, SCALE_MAX, SCALE_MIN};
/// `--test-layout`: asserts puros de la geometría de `Frame` (encaje, offset, escala, recorte y giro),
/// de serde (JSON viejo y round-trip) y de la copia sin recodificar. Sin ventana ni archivos.
pub(super) fn test_layout() -> i32 {
    let mut failed = 0;
    let mut check = |what: &str, ok: bool| {
        println!("{} {what}", if ok { "OK   " } else { "FALLA" });
        failed += !ok as i32;
    };
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let near2 = |a: [f32; 2], b: [f32; 2]| near(a[0], b[0]) && near(a[1], b[1]);
    let near4 = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b.iter()).all(|(x, y)| near(*x, *y));
    let near_uv = |a: [[f32; 2]; 4], b: [[f32; 2]; 4]| (0..4).all(|i| near2(a[i], b[i]));
    let uv_full = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];

    // 1) Default: en un lienzo el doble de ancho, entera y centrada.
    let d = Frame::default();
    let (src, canvas) = ((100.0, 100.0), (200.0, 100.0));
    check("fit_size default entera cuadrada", d.fit_size(src, canvas) == Some((100.0, 100.0)));
    let p = d.place(src, canvas).unwrap();
    check("default place centrada", near4(p.dst, [50.0, 0.0, 150.0, 100.0]) && near_uv(p.uv, uv_full));

    // 2) Offset y escala en fracciones del lienzo: la mitad, corrida a la derecha y arriba.
    let f = Frame { offset: [0.25, -0.2], scale: [0.5, 0.5], ..Frame::default() };
    let s = (1920.0, 1080.0);
    check("fit_size coincide con el lienzo", d.fit_size(s, s) == Some(s));
    check("fit_size con escala no cambia la base", f.fit_size(s, s) == Some(s));
    check("bounds a media escala corrida", f.bounds(s, s).is_some_and(|b| near4(b, [960.0, 54.0, 1920.0, 594.0])));
    check("place ídem, uv completa", f.place(s, s).is_some_and(|p| near4(p.dst, [960.0, 54.0, 1920.0, 594.0]) && near_uv(p.uv, uv_full)));

    // 3) El offset es fracción del lienzo: en un lienzo del doble, el encuadre escala igual.
    check("offset normalizado por lienzo", f.place(s, (3840.0, 2160.0)).is_some_and(|p| near4(p.dst, [1920.0, 108.0, 3840.0, 1188.0]) && near_uv(p.uv, f.place(s, s).unwrap().uv)));

    // 4) Un clip corrido que se sale del lienzo: dst recortado y uv de la parte visible; del todo afuera, None.
    let f = Frame { offset: [0.6, 0.0], ..Frame::default() };
    check("bounds afuera a la derecha", f.bounds(src, canvas).is_some_and(|b| near4(b, [170.0, 0.0, 270.0, 100.0])));
    check("place recorta al lienzo", f.place(src, canvas).is_some_and(|p| near4(p.dst, [170.0, 0.0, 200.0, 100.0])));
    check("uv de la parte visible", f.place(src, canvas).is_some_and(|p| near_uv(p.uv, [[0.0, 0.0], [0.3, 0.0], [0.3, 1.0], [0.0, 1.0]])));
    check("muy corrido a la derecha, nada visible", Frame { offset: [2.0, 0.0], ..Frame::default() }.place(src, canvas).is_none());
    check("muy corrido a la izquierda, nada visible", Frame { offset: [-2.0, 0.0], ..Frame::default() }.place(src, canvas).is_none());
    check("muy corrido abajo, nada visible", Frame { offset: [0.0, 2.0], ..Frame::default() }.place(src, canvas).is_none());

    // 5) La escala se clampea entre SCALE_MIN y SCALE_MAX (0 y 100 inclusive).
    let f = Frame { scale: [100.0, 0.0], ..Frame::default() };
    check("escala 100 y 0 se clampean", f.safe_scale() == [SCALE_MAX, SCALE_MIN]);
    check("ancho clamp alto mínimo", f.place(src, canvas).is_some_and(|p| near4(p.dst, [0.0, 47.5, 200.0, 52.5])));
    check("uv de franja horizontal", f.place(src, canvas).is_some_and(|p| near_uv(p.uv, [[0.375, 0.0], [0.625, 0.0], [0.625, 1.0], [0.375, 1.0]])));
    let f = Frame { scale: [0.0, 100.0], ..Frame::default() };
    check("bounds franja vertical", f.bounds(src, canvas).is_some_and(|b| near4(b, [97.5, -350.0, 102.5, 450.0])));
    check("uv de franja vertical", f.place(src, canvas).is_some_and(|p| near4(p.dst, [97.5, 0.0, 102.5, 100.0]) && near_uv(p.uv, [[0.0, 0.4375], [1.0, 0.4375], [1.0, 0.5625], [0.0, 0.5625]])));

    // 6) NaN e inf no rompen nada: caen a los valores seguros.
    let f = Frame { offset: [f32::NAN, f32::INFINITY], scale: [f32::NAN, f32::NEG_INFINITY], ..Frame::default() };
    check("no finitos caen a valores seguros", f.safe_offset() == [0.0, 0.0] && f.safe_scale() == [1.0, 1.0]);
    check("place sin pánico es la centrada", match (f.place(src, canvas), d.place(src, canvas)) {
        (Some(a), Some(b)) => near4(a.dst, b.dst) && near_uv(a.uv, b.uv),
        (None, None) => true,
        _ => false,
    });

    // 7) Llenar y estirar.
    let f = Frame { sizing: Sizing::Fill, ..Frame::default() };
    check("fill llena el lienzo", f.fit_size(src, canvas) == Some((200.0, 200.0)));
    check("fill recorta arriba y abajo", f.place(src, canvas).is_some_and(|p| near4(p.dst, [0.0, 0.0, 200.0, 100.0]) && near_uv(p.uv, [[0.0, 0.25], [1.0, 0.25], [1.0, 0.75], [0.0, 0.75]])));
    let f = Frame { sizing: Sizing::Stretch, ..Frame::default() };
    check("stretch toma la forma del lienzo", f.fit_size(src, canvas) == Some(canvas) && f.place(src, canvas).is_some_and(|p| near_uv(p.uv, uv_full)));

    // 8) Con recorte y giro, la uv coincide con lo que dice uv_at y src_rect.
    let f = Frame { turns: 1, flip: true, crop: [0.0, 0.0, 0.5, 1.0], offset: [0.25, 0.0], scale: [2.0, 1.0], ..Frame::default() };
    if let Some(p) = f.place(src, canvas) {
        check("uv_at coincide con las esquinas", near2(p.uv_at(0.0, 0.0), p.uv[0]) && near2(p.uv_at(1.0, 0.0), p.uv[1]) && near2(p.uv_at(1.0, 1.0), p.uv[2]) && near2(p.uv_at(0.0, 1.0), p.uv[3]));
        check("src_rect cubre la uv", {
            let r = p.src_rect();
            p.uv.iter().all(|u| u[0] >= r[0] - 1e-3 && u[0] <= r[2] + 1e-3 && u[1] >= r[1] - 1e-3 && u[1] <= r[3] + 1e-3)
        });
    } else {
        check("uv_at coincide con las esquinas", false);
    }

    // 9) is_plain: solo lo que no mueve ni escala la imagen.
    check("default es plain", d.is_plain());
    check("con offset no es plain", !Frame { offset: [0.25, 0.0], ..Frame::default() }.is_plain());
    check("con escala no es plain", !Frame { scale: [1.5, 1.5], ..Frame::default() }.is_plain());
    check("llenar con forma igual sigue plain", Frame { sizing: Sizing::Fill, ..Frame::default() }.is_plain());
    check("girada no es plain", !Frame { turns: 1, ..Frame::default() }.is_plain());
    check("recortada no es plain", !Frame { crop: [0.0, 0.0, 0.5, 1.0], ..Frame::default() }.is_plain());

    // 10) Serde: un JSON viejo (sin offset/escala) completa los defaults, y el nuevo viaja y vuelve igual.
    let old = serde_json::from_str::<Frame>(r#"{"turns":1,"flip":true,"crop":[0.0,0.0,0.5,1.0],"sizing":"Whole"}"#).unwrap();
    check("JSON viejo completa offset y escala", old == Frame { turns: 1, flip: true, crop: [0.0, 0.0, 0.5, 1.0], ..Frame::default() });
    let f = Frame { turns: 2, flip: false, crop: [0.25, 0.0, 0.75, 1.0], sizing: Sizing::Fill, offset: [0.1, -0.3], scale: [1.5, 0.25] };
    check("round-trip con los campos nuevos", serde_json::from_str::<Frame>(&serde_json::to_string(&f).unwrap()).unwrap() == f);

    // 11) Copia sin recodificar: con offset o escala hay que recodificar; con la cámara, también.
    let clip = |frame: Frame| Clip {
        id: 1,
        path: PathBuf::from("clip.mp4"),
        start: 0,
        len: 10_000_000,
        src_in: 0,
        speed: 1.0,
        fade: (0, 0),
        xfade: (0, 0),
        gain: 1.0,
        curves: Default::default(),
        frame,
    };
    let edit = |frame: Frame, cam: bool| Edit {
        video: vec![vec![clip(frame)]],
        audio: Vec::new(),
        cam_clips: if cam { vec![clip(Frame::default())] } else { Default::default() },
        ratio: None,
        cam: cam.then(media::Overlay::new),
    };
    check("plain y sin cámara: copia", edit(Frame::default(), false).copy_parts((1920, 1080)).is_some());
    check("con offset: no copia", edit(Frame { offset: [0.25, 0.0], ..Frame::default() }, false).copy_parts((1920, 1080)).is_none());
    check("con escala: no copia", edit(Frame { scale: [1.5, 1.5], ..Frame::default() }, false).copy_parts((1920, 1080)).is_none());
    check("llenar con forma igual: copia", edit(Frame { sizing: Sizing::Fill, ..Frame::default() }, false).copy_parts((1920, 1080)).is_some());
    check("con cámara: no copia", edit(Frame::default(), true).copy_parts((1920, 1080)).is_none());

    // La caja de la cámara: la caja base, con corrida, escala y recorte (lienzo de 1000×1000).
    let cam_canvas = (1000.0_f32, 1000.0_f32);
    let cam = media::Overlay::new();
    let base = cam.place(cam_canvas);
    check("caja base abajo a la derecha, mediana", base == [770.0, 770.0, 970.0, 970.0]);
    check("sin tocar nada, bounds y placed son la caja base", cam.bounds(cam_canvas) == base && cam.placed(cam_canvas).is_some_and(|p| p.dst == base && near_uv(p.uv, uv_full)));
    check("la caja base no está centrada en el lienzo", !cam.is_centered(cam_canvas));
    let old = serde_json::from_str::<media::Overlay>(r#"{"corner":2,"size":0.2,"visible":[]}"#).unwrap();
    check("JSON viejo de la cámara completa el encuadre", old == cam);
    let f = media::Overlay { corner: 0, size: 0.3, offset: [0.1, -0.05], scale: [1.5, 0.8], crop: [0.1, 0.1, 0.9, 0.9], ..media::Overlay::new() };
    check("round-trip de la cámara con su encuadre", serde_json::from_str::<media::Overlay>(&serde_json::to_string(&f).unwrap()).unwrap() == f);
    let f = media::Overlay { offset: [0.1, -0.05], ..media::Overlay::new() };
    check("corrida: bounds, dst y uv", near4(f.bounds(cam_canvas), [870.0, 720.0, 1070.0, 920.0]) && f.placed(cam_canvas).is_some_and(|p| near4(p.dst, [870.0, 720.0, 1000.0, 920.0]) && near_uv(p.uv, [[0.0, 0.0], [0.65, 0.0], [0.65, 1.0], [0.0, 1.0]])));
    let f = media::Overlay { scale: [0.5, 2.0], ..media::Overlay::new() };
    check("escalada: bounds, dst y uv", near4(f.bounds(cam_canvas), [820.0, 670.0, 920.0, 1070.0]) && f.placed(cam_canvas).is_some_and(|p| near4(p.dst, [820.0, 670.0, 920.0, 1000.0]) && near_uv(p.uv, [[0.0, 0.0], [1.0, 0.0], [1.0, 0.825], [0.0, 0.825]])));
    let f = media::Overlay { crop: [0.25, 0.1, 0.75, 0.9], ..media::Overlay::new() };
    check("recorte: la caja base con la uv del recorte", f.placed(cam_canvas).is_some_and(|p| near4(p.dst, base) && near_uv(p.uv, [[0.25, 0.1], [0.75, 0.1], [0.75, 0.9], [0.25, 0.9]])));
    let f = media::Overlay { offset: [0.1, -0.05], crop: [0.25, 0.1, 0.75, 0.9], ..media::Overlay::new() };
    check("recorte y corrida juntos", f.placed(cam_canvas).is_some_and(|p| near4(p.dst, [870.0, 720.0, 1000.0, 920.0]) && near_uv(p.uv, [[0.25, 0.1], [0.575, 0.1], [0.575, 0.9], [0.25, 0.9]])));
    check("muy corrida, nada visible", media::Overlay { offset: [2.0, 0.0], ..media::Overlay::new() }.placed(cam_canvas).is_none());
    let mut c = cam.clone();
    c.center(cam_canvas);
    check("centrarla deja la caja en el centro", c.offset == [-0.37, -0.37] && c.bounds(cam_canvas) == [400.0, 400.0, 600.0, 600.0] && c.is_centered(cam_canvas));
    let mut c = media::Overlay { size: 0.3, ..media::Overlay::new() };
    c.center(cam_canvas);
    check("centrada con caja grande", c.offset == [-0.32, -0.32] && c.bounds(cam_canvas) == [350.0, 350.0, 650.0, 650.0]);
    let f = media::Overlay { offset: [f32::NAN, f32::INFINITY], scale: [f32::NAN, f32::NEG_INFINITY], crop: [f32::NAN, 0.0, 0.5, 1.0], ..media::Overlay::new() };
    check(
        "no finitos caen a valores seguros",
        f.safe_offset() == [0.0, 0.0] && f.safe_scale() == [1.0, 1.0] && f.safe_crop() == [0.0, 0.0, 1.0, 1.0] && f.placed(cam_canvas).is_some_and(|p| p.dst == base),
    );
    check("la escala se clampea", media::Overlay { scale: [100.0, 0.0], ..media::Overlay::new() }.safe_scale() == [SCALE_MAX, SCALE_MIN]);
    check("recorte chico cae al entero", media::Overlay { crop: [0.5, 0.5, 0.5005, 0.5006], ..media::Overlay::new() }.safe_crop() == [0.0, 0.0, 1.0, 1.0]);

    failed.min(1)
}
