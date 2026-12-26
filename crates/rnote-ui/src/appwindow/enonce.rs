//! une zone de l'écran (l'énoncé sur le site) collée en image sous le dernier trait.

use crate::RnAppWindow;
use gtk4::{gio, glib, prelude::*};

pub(crate) async fn coller(appwindow: &RnAppWindow) {
    let Some(canvas) = appwindow.active_tab_canvas() else {
        return;
    };
    let image = glib::user_runtime_dir().join("rnote-enonce.png");
    let _ = std::fs::remove_file(&image);
    let capture = gio::Subprocess::newv(
        &[
            "spectacle".as_ref(),
            "-b".as_ref(),
            "-n".as_ref(),
            "-r".as_ref(),
            "-o".as_ref(),
            image.as_os_str(),
        ],
        gio::SubprocessFlags::NONE,
    );
    let Ok(capture) = capture else {
        appwindow.overlays().dispatch_toast_error("Spectacle n'a pas pu se lancer");
        return;
    };
    let _ = capture.wait_future().await;
    let Ok(bytes) = std::fs::read(&image) else {
        return;
    };
    let _ = std::fs::remove_file(&image);

    let pos = {
        let engine = canvas.engine_ref();
        let sp = engine.document.config.background.pattern_size[1];
        match engine.last_stroke_bounds() {
            Some(b) => na::vector![engine.writing_left(b.mins[0]), b.maxs[1] + sp * 0.5],
            None => {
                let v = engine.camera.viewport();
                na::vector![engine.writing_left(v.mins[0]), v.mins[1] + sp]
            }
        }
    };
    if let Err(e) = canvas.load_in_bitmapimage_bytes(bytes, Some(pos), true).await {
        appwindow.overlays().dispatch_toast_error(&format!("Image pas collée : {e}"));
        return;
    }
    appwindow.overlays().penpicker().brush_toggle().set_active(true);
    let widget_flags = canvas.engine_mut().camera_to_last_stroke();
    appwindow.handle_widget_flags(widget_flags, &canvas);
}
