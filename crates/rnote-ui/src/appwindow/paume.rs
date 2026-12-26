// Resting palm of a left-handed writer, for the whole window (page and side bar).
// ~/.config/rnote-marge/paume holds the mode, "gauche" (default), "stylet" or "rien",
// then how long the palm is still ignored after the tip lifts, in ms (300 when absent).
//   gauche: while the tip writes, a finger landing left of it, or just right of it, is the palm;
//           fingers further right (the other hand) still move the page.
//   stylet: every finger landing while the tip writes is ignored.
//   rien:   nothing is filtered.
// A hovering pen ignores nothing: the hand or a finger moves the page at once.
// While the window is active, palm-guard is told to leave the touchscreen alone.

use crate::RnAppWindow;
use adw::prelude::*;
use gtk4::{EventControllerLegacy, PropagationPhase, gdk, glib};
use rnote_engine::carnet;
use std::cell::RefCell;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
enum Mode {
    Gauche,
    Stylet,
    Rien,
}

fn setting() -> (Mode, Duration) {
    let path = glib::user_config_dir().join("rnote-marge").join("paume");
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut words = text.split_whitespace();
    let mode = match words.next() {
        Some("rien") => Mode::Rien,
        Some("stylet") => Mode::Stylet,
        _ => Mode::Gauche,
    };
    let after = words.next().and_then(|w| w.parse().ok()).unwrap_or(300);
    (mode, Duration::from_millis(after.min(5000)))
}

#[derive(Debug)]
struct Paume {
    mode: Mode,
    after: Duration,
    down: bool,
    pen: Option<(f64, f64)>,
    lifted: Option<Instant>,
    palms: Vec<usize>,
    // fingers let through, with where they are: the palm often lands just before the tip
    touches: Vec<(usize, f64)>,
    // let through at first, then found to be the palm: they stop moving the page
    late: Vec<usize>,
}

impl Paume {
    /// How far right of the tip the palm may still land, in window pixels.
    const RIGHT_OF_PEN: f64 = 40.0;

    fn is_palm(&self, x: Option<f64>) -> bool {
        match (self.mode, self.pen, x) {
            (Mode::Gauche, Some((pen_x, _)), Some(x)) => x < pen_x + Self::RIGHT_OF_PEN,
            _ => true,
        }
    }

    fn swallow(&mut self, event: &gdk::Event) -> bool {
        if self.mode == Mode::Rien {
            return false;
        }
        let now = Instant::now();
        let kind = event.event_type();
        let from_pen = event.device_tool().is_some()
            || event.device().is_some_and(|d| {
                matches!(d.source(), gdk::InputSource::Pen | gdk::InputSource::TabletPad)
            });
        if from_pen {
            if let Some(pos) = event.position() {
                self.pen = Some(pos);
            }
            match kind {
                gdk::EventType::ButtonPress => {
                    self.down = true;
                    let (late, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.touches)
                        .into_iter()
                        .partition(|(_, x)| self.is_palm(Some(*x)));
                    self.touches = keep;
                    if !late.is_empty() {
                        carnet::note("paume_tardive", vec![("doigts", late.len().into())]);
                    }
                    self.late.extend(late.into_iter().map(|(id, _)| id));
                }
                gdk::EventType::ButtonRelease | gdk::EventType::ProximityOut if self.down => {
                    self.down = false;
                    self.lifted = Some(now);
                }
                _ => {}
            }
            return false;
        }
        let id = event.event_sequence().as_ptr() as usize;
        let x = event.position().map(|(x, _)| x);
        match kind {
            gdk::EventType::TouchBegin => {
                let writing =
                    self.down || self.lifted.is_some_and(|t| now.duration_since(t) <= self.after);
                let palm = writing && self.is_palm(x);
                // how long after the tip lifted (-1 : it still writes, or never wrote), how far right of it
                let since = match self.lifted {
                    Some(t) if !self.down => now.duration_since(t).as_millis().min(60_000) as i64,
                    _ => -1,
                };
                let right = x.zip(self.pen).map_or(0.0, |(x, (pen_x, _))| (x - pen_x).round());
                carnet::note(
                    if palm { "paume_ignoree" } else { "doigt_accepte" },
                    vec![
                        ("ecrit", self.down.into()),
                        ("apres_ms", since.into()),
                        ("a_droite", right.into()),
                        ("delai_ms", (self.after.as_millis() as u64).into()),
                    ],
                );
                if palm {
                    self.palms.push(id);
                } else if let Some(x) = x {
                    self.touches.push((id, x));
                }
                palm
            }
            gdk::EventType::TouchUpdate => {
                if let (Some(t), Some(x)) = (self.touches.iter_mut().find(|(i, _)| *i == id), x) {
                    t.1 = x;
                }
                self.palms.contains(&id) || self.late.contains(&id)
            }
            gdk::EventType::TouchEnd | gdk::EventType::TouchCancel => {
                // a late palm's end goes through, so the page is let go where it stopped
                let palm = self.palms.contains(&id);
                self.palms.retain(|i| *i != id);
                self.late.retain(|i| *i != id);
                self.touches.retain(|(i, _)| *i != id);
                palm
            }
            _ => false,
        }
    }
}

fn tell_palm_guard(active: bool) {
    // O_NONBLOCK: fails at once when palm-guard is not reading
    if let Ok(mut fifo) = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(0o4000)
        .open("/run/palm-guard.fifo")
    {
        let _ = fifo.write_all(if active { b"r1\n" } else { b"r0\n" });
    }
}

pub(crate) fn setup(appwindow: &RnAppWindow) {
    let (mode, after) = setting();
    let paume = RefCell::new(Paume {
        mode,
        after,
        down: false,
        pen: None,
        lifted: None,
        palms: Vec::new(),
        touches: Vec::new(),
        late: Vec::new(),
    });
    let controller = EventControllerLegacy::new();
    controller.set_propagation_phase(PropagationPhase::Capture);
    controller.connect_event(move |_, event| {
        if paume.borrow_mut().swallow(event) {
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    appwindow.add_controller(controller);

    appwindow.connect_is_active_notify(|w| tell_palm_guard(w.is_active()));
    appwindow.connect_destroy(|_| tell_palm_guard(false));
}
