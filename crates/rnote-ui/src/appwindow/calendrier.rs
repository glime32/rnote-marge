//! un calendrier des brouillons ; un jour en violet a un brouillon, le toucher l'ouvre.

use crate::RnAppWindow;
use gtk4::{gio, glib, glib::clone, prelude::*, subclass::prelude::ObjectSubclassIsExt};
use std::path::PathBuf;

/// Drafts by day (AAAA-MM-JJ), in Brouillons or already moved to a subject.
fn brouillons() -> Vec<(String, PathBuf)> {
    let racine = glib::home_dir().join("Documents").join("Rnote");
    let mut trouves = vec![];
    let dossiers = std::fs::read_dir(&racine).into_iter().flatten().flatten().map(|e| e.path());
    for dossier in dossiers.filter(|d| d.is_dir()) {
        for f in std::fs::read_dir(&dossier).into_iter().flatten().flatten() {
            let nom = f.file_name().to_string_lossy().to_string();
            let Some(base) = nom.strip_suffix(".rnote") else {
                continue;
            };
            let jour = base.get(..10).unwrap_or_default();
            let date_ok = jour.len() == 10
                && jour.char_indices().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() });
            if date_ok && (base.len() == 10 || base[10..].starts_with('-')) {
                trouves.push((jour.to_string(), f.path()));
            }
        }
    }
    trouves.sort();
    trouves
}

fn marquer(calendrier: &gtk4::Calendar) {
    calendrier.clear_marks();
    let date = calendrier.date();
    let mois = format!("{:04}-{:02}-", date.year(), date.month());
    for (jour, _) in brouillons() {
        if let Some(j) = jour.strip_prefix(&mois).and_then(|j| j.parse::<u32>().ok()) {
            calendrier.mark_day(j);
        }
    }
}

impl RnAppWindow {
    pub(crate) fn setup_calendrier(&self) {
        let calendrier = gtk4::Calendar::new();
        calendrier.add_css_class("brouillons");
        let popover = gtk4::Popover::builder().child(&calendrier).build();
        let button = gtk4::MenuButton::builder()
            .icon_name("marge-calendar-symbolic")
            .tooltip_text("Brouillons par date")
            .popover(&popover)
            .build();
        self.main_header().imp().right_buttons_box.prepend(&button);
        let action = gio::SimpleAction::new("calendrier", None);
        self.add_action(&action);
        action.connect_activate(clone!(
            #[weak(rename_to=appwindow)]
            self,
            #[weak]
            button,
            move |_, _| {
                appwindow.montrer_barre_haut(true);
                button.popup();
            }
        ));

        popover.connect_show(clone!(
            #[weak]
            calendrier,
            move |_| {
                if let Ok(now) = glib::DateTime::now_local() {
                    calendrier.select_day(&now);
                }
                marquer(&calendrier);
            }
        ));
        for signal in ["next-month", "prev-month", "next-year", "prev-year"] {
            calendrier.connect_local(signal, false, |v| {
                if let Ok(c) = v[0].get::<gtk4::Calendar>() {
                    marquer(&c);
                }
                None
            });
        }
        calendrier.connect_day_selected(clone!(
            #[weak(rename_to=appwindow)]
            self,
            #[weak]
            popover,
            move |c| {
                let Ok(jour) = c.date().format("%F") else {
                    return;
                };
                let Some((_, fichier)) = brouillons().into_iter().find(|(j, _)| *j == jour) else {
                    return;
                };
                popover.popdown();
                glib::spawn_future_local(clone!(
                    #[weak]
                    appwindow,
                    async move {
                        appwindow
                            .open_file_w_dialogs(gio::File::for_path(&fichier), None, true)
                            .await;
                    }
                ));
            }
        ));
    }
}
