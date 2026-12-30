//! La barre du haut est posée sur la feuille, cachée. Elle vient quand le stylet ou la souris survole
//! le bord haut de la fenêtre, ou quand un doigt touche ce bord, et part quand on s'en éloigne.
//! Rien ne change de taille : la feuille ne bouge pas et n'est pas recalculée.

use super::RnAppWindow;
use gtk4::{gdk, glib, glib::clone, graphene, prelude::*, subclass::prelude::*};
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

const BORD: f64 = 8.0;
const BORD_DOIGT: f64 = 24.0;
/// Autour de la barre, avant de la considérer comme quittée.
const MARGE: f64 = 10.0;
/// Un passage plus court au bord, entre deux traits, ne la fait pas venir.
const ATTENTE: Duration = Duration::from_millis(120);
const DEPART: Duration = Duration::from_millis(700);
/// Un doigt posé juste après le stylet est la paume.
const PAUME: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub(crate) struct BarreHaut {
    montree: Cell<bool>,
    par_doigt: Cell<bool>,
    minuterie: RefCell<Option<glib::SourceId>>,
    stylet: Cell<Option<Instant>>,
}

impl BarreHaut {
    fn arreter(&self) {
        if let Some(id) = self.minuterie.take() {
            id.remove();
        }
    }
}

fn menu_ouvert(widget: &gtk4::Widget) -> bool {
    let mut enfant = widget.first_child();
    while let Some(e) = enfant {
        if e.is::<gtk4::Popover>() {
            if e.is_visible() {
                return true;
            }
        } else if menu_ouvert(&e) {
            return true;
        }
        enfant = e.next_sibling();
    }
    false
}

impl RnAppWindow {
    pub(super) fn setup_barre_haut(&self) {
        self.montrer_barre_haut(false);
        let entrees = gtk4::EventControllerLegacy::builder()
            .name("barre_haut")
            .propagation_phase(gtk4::PropagationPhase::Capture)
            .build();
        entrees.connect_event(clone!(
            #[weak(rename_to=appwindow)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, event| appwindow.survol_barre_haut(event)
        ));
        self.add_controller(entrees);
    }

    pub(crate) fn montrer_barre_haut(&self, montrer: bool) {
        let etat = &self.imp().barre_haut;
        etat.arreter();
        etat.montree.set(montrer);
        etat.par_doigt.set(false);
        let barre = self.main_header();
        if montrer {
            barre.remove_css_class("rentree");
        } else {
            barre.add_css_class("rentree");
        }
        barre.set_can_target(montrer);
    }

    fn quitter_barre_haut(&self) {
        if !menu_ouvert(self.main_header().upcast_ref()) {
            self.montrer_barre_haut(false);
        }
    }

    fn survol_barre_haut(&self, event: &gdk::Event) -> glib::Propagation {
        let etat = &self.imp().barre_haut;
        // les menus ont leur propre surface
        if event.surface() != self.surface() {
            return glib::Propagation::Proceed;
        }
        let stylet = event.device_tool().is_some();
        if stylet {
            etat.stylet.set(Some(Instant::now()));
        }
        let y = event.position().map(|(_, y)| y - self.surface_transform().1);

        match (event.event_type(), y) {
            // EnterNotify : le pointeur arrive par le haut et ne bouge plus
            (gdk::EventType::MotionNotify | gdk::EventType::EnterNotify, Some(y)) => {
                let pose = event.modifier_state().intersects(
                    gdk::ModifierType::BUTTON1_MASK
                        | gdk::ModifierType::BUTTON2_MASK
                        | gdk::ModifierType::BUTTON3_MASK,
                );
                if etat.montree.get() {
                    if self.hors_barre_haut(y) {
                        self.quitter_barre_haut();
                    } else {
                        etat.arreter();
                    }
                } else if pose || y > BORD {
                    etat.arreter();
                } else if etat.minuterie.borrow().is_none() {
                    let id = glib::timeout_add_local_once(
                        ATTENTE,
                        clone!(
                            #[weak(rename_to=appwindow)]
                            self,
                            move || {
                                appwindow.imp().barre_haut.minuterie.take();
                                appwindow.montrer_barre_haut(true);
                            }
                        ),
                    );
                    etat.minuterie.replace(Some(id));
                }
            }
            (gdk::EventType::ButtonPress, Some(y)) => {
                if !etat.montree.get() {
                    etat.arreter();
                } else if self.hors_barre_haut(y) {
                    self.quitter_barre_haut();
                }
            }
            (gdk::EventType::LeaveNotify | gdk::EventType::ProximityOut, _) => {
                etat.arreter();
                if etat.montree.get() && !etat.par_doigt.get() {
                    self.partir_bientot();
                }
            }
            (gdk::EventType::TouchBegin, Some(y)) => {
                let paume = etat.stylet.get().is_some_and(|t| t.elapsed() < PAUME);
                if etat.montree.get() {
                    if self.hors_barre_haut(y) {
                        self.quitter_barre_haut();
                    }
                } else if y <= BORD_DOIGT && !paume {
                    self.montrer_barre_haut(true);
                    etat.par_doigt.set(true);
                    return glib::Propagation::Stop;
                }
            }
            _ => {}
        }
        glib::Propagation::Proceed
    }

    fn hors_barre_haut(&self, y: f64) -> bool {
        let barre = self.main_header();
        let bas = graphene::Point::new(0.0, barre.height() as f32);
        barre.compute_point(self, &bas).is_none_or(|p| y > p.y() as f64 + MARGE)
    }

    /// Stylet ou souris hors de la fenêtre : la barre part, ou attend la fermeture de son menu.
    fn partir_bientot(&self) {
        let id = glib::timeout_add_local(
            DEPART,
            clone!(
                #[weak(rename_to=appwindow)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if menu_ouvert(appwindow.main_header().upcast_ref()) {
                        return glib::ControlFlow::Continue;
                    }
                    appwindow.imp().barre_haut.minuterie.take();
                    appwindow.montrer_barre_haut(false);
                    glib::ControlFlow::Break
                }
            ),
        );
        self.imp().barre_haut.minuterie.replace(Some(id));
    }
}
