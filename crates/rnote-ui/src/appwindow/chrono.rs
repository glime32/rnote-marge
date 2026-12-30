//! un compte à rebours discret pour les examens blancs, en haut de la fenêtre.

use crate::RnAppWindow;
use gtk4::{gio, glib, glib::clone, prelude::*, subclass::prelude::ObjectSubclassIsExt};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn afficher(reste: Duration) -> String {
    let s = reste.as_secs();
    format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

impl RnAppWindow {
    pub(crate) fn setup_chrono(&self) {
        let label = gtk4::Label::builder().visible(false).build();
        label.add_css_class("dim-label");
        label.add_css_class("numeric");
        label.add_css_class("caption");
        let menu = gio::Menu::new();
        for (texte, minutes) in [("1 h", 60), ("1 h 30", 90), ("2 h", 120), ("Arrêter", 0)] {
            menu.append(Some(texte), Some(&format!("win.chrono({minutes})")));
        }
        let bulle = gtk4::PopoverMenu::from_model(Some(&menu));
        let button = gtk4::Button::from_icon_name("marge-alarm-symbolic");
        button.connect_clicked(clone!(
            #[weak(rename_to=appwindow)]
            self,
            move |_| appwindow.main_header().ouvrir_bulle(&bulle)
        ));
        self.main_header().ajouter_outil(&button, "Chrono");
        self.main_header().imp().right_buttons_box.prepend(&label);

        let tic: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
        let action = gio::SimpleAction::new("chrono", Some(glib::VariantTy::INT32));
        self.add_action(&action);
        action.connect_activate(clone!(
            #[weak(rename_to=appwindow)]
            self,
            move |_, param| {
                if let Some(id) = tic.borrow_mut().take() {
                    id.remove();
                }
                label.remove_css_class("accent");
                let minutes = param.and_then(|p| p.get::<i32>()).unwrap_or(0);
                if minutes <= 0 {
                    label.set_visible(false);
                    return;
                }
                let fin = Instant::now() + Duration::from_secs(minutes as u64 * 60);
                label.set_text(&afficher(fin - Instant::now()));
                label.set_visible(true);
                let id = glib::timeout_add_seconds_local(
                    1,
                    clone!(
                        #[weak]
                        label,
                        #[weak]
                        appwindow,
                        #[strong]
                        tic,
                        #[upgrade_or]
                        glib::ControlFlow::Break,
                        move || {
                            let reste = fin.saturating_duration_since(Instant::now());
                            if reste.is_zero() {
                                label.set_text("Temps écoulé");
                                label.add_css_class("accent");
                                appwindow.overlays().dispatch_toast_text("Temps écoulé", None);
                                tic.borrow_mut().take();
                                return glib::ControlFlow::Break;
                            }
                            label.set_text(&afficher(reste));
                            glib::ControlFlow::Continue
                        }
                    ),
                );
                tic.borrow_mut().replace(id);
            }
        ));
    }
}
