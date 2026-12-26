//! What happened, to look into a bug afterwards, and when each stroke was written: the pauses between
//! strokes are how long the writer thought. One JSON line per event, read with the command « journaux rnote ».
//! A thread of its own writes, so the page never waits for the disk. Does nothing until `open`.

use crate::journal::{self, V};
use std::sync::{OnceLock, mpsc};

type Details = Vec<(&'static str, V)>;
static LINES: OnceLock<mpsc::Sender<(bool, &'static str, Details)>> = OnceLock::new();

pub fn open(version: &str) {
    let (tx, rx) = mpsc::channel::<(bool, &'static str, Details)>();
    if LINES.set(tx).is_err() {
        return;
    }
    journal::ouvrir("rnote", version);
    std::thread::spawn(move || {
        for (error, event, details) in rx {
            if error {
                journal::erreur(event, &details);
            } else {
                journal::noter(event, &details);
            }
        }
    });
}

pub fn note(event: &'static str, details: Details) {
    if let Some(lines) = LINES.get() {
        let _ = lines.send((false, event, details));
    }
}

pub fn error(event: &'static str, details: Details) {
    if let Some(lines) = LINES.get() {
        let _ = lines.send((true, event, details));
    }
}
