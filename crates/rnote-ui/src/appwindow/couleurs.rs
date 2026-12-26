//! les 3 couleurs les plus utilisées dans les notes des 14 derniers jours passent en tête
//! de la palette, en plus gros.

use crate::RnAppWindow;
use crate::colorpicker::RnColorSetter;
use gtk4::{gio, glib, glib::clone, prelude::*};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const RECENT: Duration = Duration::from_secs(14 * 24 * 3600);
const FAVOURITES: usize = 3;

fn recent_notes(dir: &Path, depth: u32, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                recent_notes(&path, depth - 1, found);
            }
        } else if path.extension().is_some_and(|e| e == "rnote")
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < RECENT)
        {
            found.push(path);
        }
    }
}

fn stroke_colors(path: &Path) -> Vec<[f64; 3]> {
    let mut text = String::new();
    let Ok(file) = std::fs::File::open(path) else {
        return vec![];
    };
    if flate2::read::GzDecoder::new(file).read_to_string(&mut text).is_err() {
        return vec![];
    }
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return vec![];
    };
    let Some(strokes) = json["data"]["engine_snapshot"]["stroke_components"].as_array() else {
        return vec![];
    };
    strokes
        .iter()
        .filter_map(|s| s["value"]["brushstroke"]["style"].as_object()?.values().next())
        .filter_map(|style| {
            let c = &style["stroke_color"];
            Some([c["r"].as_f64()?, c["g"].as_f64()?, c["b"].as_f64()?])
        })
        .collect()
}

/// How many strokes of the recent notes use each color of the palette.
fn count(palette: &[[f64; 3]]) -> Vec<usize> {
    let mut notes = vec![];
    recent_notes(&glib::home_dir().join("Documents").join("Rnote"), 2, &mut notes);
    let mut counts = vec![0; palette.len()];
    for color in notes.iter().flat_map(|n| stroke_colors(n)) {
        let dist = |p: &[f64; 3]| (0..3).map(|i| (p[i] - color[i]).powi(2)).sum::<f64>();
        if let Some((i, p)) = palette
            .iter()
            .enumerate()
            .min_by(|a, b| dist(a.1).total_cmp(&dist(b.1)))
            && dist(p) < 0.03 * 0.03
        {
            counts[i] += 1;
        }
    }
    counts
}

impl RnAppWindow {
    pub(crate) fn sort_palette(&self) {
        let cp = self.overlays().colorpicker();
        let setters: Vec<RnColorSetter> = vec![
            cp.setter_1(),
            cp.setter_2(),
            cp.setter_3(),
            cp.setter_4(),
            cp.setter_5(),
            cp.setter_6(),
            cp.setter_7(),
            cp.setter_8(),
            cp.setter_9(),
        ];
        let colors: Vec<gtk4::gdk::RGBA> = setters.iter().map(|s| s.color()).collect();
        let palette: Vec<[f64; 3]> = colors
            .iter()
            .map(|c| [c.red() as f64, c.green() as f64, c.blue() as f64])
            .collect();
        glib::spawn_future_local(clone!(
            #[strong]
            setters,
            async move {
                let Ok(counts) = gio::spawn_blocking(move || count(&palette)).await else {
                    return;
                };
                let mut order: Vec<usize> = (0..counts.len()).collect();
                order.sort_by_key(|i| std::cmp::Reverse(counts[*i]));
                let top: Vec<usize> = order
                    .into_iter()
                    .take(FAVOURITES)
                    .filter(|i| counts[*i] > 0)
                    .collect();
                let rest = (0..counts.len()).filter(|i| !top.contains(i));
                for (k, (setter, i)) in setters.iter().zip(top.iter().copied().chain(rest)).enumerate() {
                    if setter.color() != colors[i] {
                        setter.set_color(colors[i]);
                    }
                    let size = if k < top.len() { 42 } else { 34 };
                    setter.set_size_request(size, size);
                }
            }
        ));
    }
}
