// Modules
pub mod animation;
pub mod config;
pub mod export;
pub mod import;
pub mod loupe;
pub mod rendering;
pub mod snapshot;
pub mod strokecontent;
pub mod visual_debug;

// Re-exports
pub use animation::Animation;
pub use config::EngineConfig;
pub use config::EngineConfigShared;
pub use export::ExportPrefs;
pub use import::ImportPrefs;
pub use snapshot::EngineSnapshot;
pub use strokecontent::StrokeContent;

// Imports
use crate::Image;
use crate::carnet;
use crate::document::Layout;
use crate::pens::PenMode;
use crate::pens::{Pen, PenStyle};
use crate::store::StrokeKey;
use crate::store::render_comp::{self, RenderCompState};
use crate::strokes::Stroke;
use crate::strokes::content::GeneratedContentImages;
use crate::strokes::textstroke::{TextAttribute, TextStyle};
use crate::{Camera, Document, PenHolder, StrokeStore};
use crate::{SelectionCollision, WidgetFlags};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use futures::channel::{mpsc, oneshot};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use rnote_compose::eventresult::EventPropagation;
use rnote_compose::ext::AabbExt;
use rnote_compose::penevent::{PenEvent, PenProgress, ShortcutKey};
use rnote_compose::{Color, SplitOrder};
use serde::{Deserialize, Serialize};
use snapshot::Snapshotable;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tracing::error;

/// An immutable view into the engine, excluding the penholder.
#[derive(Debug)]
pub struct EngineView<'a> {
    pub tasks_tx: EngineTaskSender,
    pub config: &'a EngineConfig,
    pub document: &'a Document,
    pub store: &'a StrokeStore,
    pub camera: &'a Camera,
    #[cfg(feature = "ui")]
    pub audioplayer: &'a Option<crate::AudioPlayer>,
    pub animation: &'a Animation,
}

/// Constructs an `EngineView` from an identifier containing an `Engine` instance.
#[macro_export]
macro_rules! engine_view {
    ($engine:ident) => {
        $crate::engine::EngineView {
            tasks_tx: $engine.tasks_tx.clone(),
            config: &$engine.config.read(),
            document: &$engine.document,
            store: &$engine.store,
            camera: &$engine.camera,
            #[cfg(feature = "ui")]
            audioplayer: &$engine.audioplayer,
            animation: &$engine.animation,
        }
    };
}

/// A mutable view into the engine, excluding the penholder.
#[derive(Debug)]
pub struct EngineViewMut<'a> {
    pub tasks_tx: EngineTaskSender,
    pub config: &'a mut EngineConfig,
    pub document: &'a mut Document,
    pub store: &'a mut StrokeStore,
    pub camera: &'a mut Camera,
    #[cfg(feature = "ui")]
    pub audioplayer: &'a mut Option<crate::AudioPlayer>,
    pub animation: &'a mut Animation,
}

/// Constructs an `EngineViewMut` from an identifier containing an `Engine` instance.
#[macro_export]
macro_rules! engine_view_mut {
    ($engine:ident) => {
        $crate::engine::EngineViewMut {
            tasks_tx: $engine.tasks_tx.clone(),
            config: &mut $engine.config.write(),
            document: &mut $engine.document,
            store: &mut $engine.store,
            camera: &mut $engine.camera,
            #[cfg(feature = "ui")]
            audioplayer: &mut $engine.audioplayer,
            animation: &mut $engine.animation,
        }
    };
}

impl EngineViewMut<'_> {
    // Converts itself to the immutable view.
    pub(crate) fn as_im<'m>(&'m self) -> EngineView<'m> {
        EngineView::<'m> {
            tasks_tx: self.tasks_tx.clone(),
            config: self.config,
            document: self.document,
            store: self.store,
            camera: self.camera,
            #[cfg(feature = "ui")]
            audioplayer: self.audioplayer,
            animation: self.animation,
        }
    }
}

#[derive(Debug, Clone)]
/// An engine task, usually coming from a spawned thread and to be processed with [Engine::handle_engine_task].
pub enum EngineTask {
    /// Replace the images for rendering of the given stroke.
    ///
    /// The state of the render component should be set **before** spawning a thread, generating images and sending this task,
    /// to avoid spawning large amounts of already outdated rendering tasks when checking the render component's state on resize/zooming, etc. .
    UpdateStrokeWithImages {
        /// The stroke key.
        key: StrokeKey,
        /// The generated images.
        images: GeneratedContentImages,
        /// The image scale-factor the render task was using while generating the images.
        image_scale: f64,
    },
    /// Appends the images to the rendering of the given stroke.
    ///
    /// The state of the render component should be set **before** spawning a thread, generating images and sending this task,
    /// to avoid spawning large amounts of already outdated rendering tasks when checking the render component's state on resize/zooming, etc. .
    AppendImagesToStroke {
        /// The stroke key
        key: StrokeKey,
        /// The generated images
        images: GeneratedContentImages,
    },
    /// Requests that the typewriter cursor should be blinked/toggled
    BlinkTypewriterCursor,
    /// Change the permanent zoom to the given value
    Zoom(f64),
    /// A dot made two seconds ago: removed if no ink is near it.
    StrayDot(StrokeKey),
    /// The tip may have rested long enough at the end of its stroke to make it a shape.
    Hold,
    /// The next step of the page gliding up under the writing.
    Follow,
    /// Indicates that the application is quitting. Sent to quit the handler which receives the tasks.
    Quit,
}

#[derive(Debug, Clone)]
pub struct EngineTaskSender(mpsc::UnboundedSender<EngineTask>);

impl EngineTaskSender {
    pub fn send(&self, task: EngineTask) {
        if let Err(e) = self.0.unbounded_send(task) {
            let err = format!("{e:?}");
            error!(
                "Failed to send engine task {:?}, Err: {err}",
                e.into_inner()
            );
        }
    }
}

#[derive(Debug)]
pub struct EngineTaskReceiver(mpsc::UnboundedReceiver<EngineTask>);

impl EngineTaskReceiver {
    pub fn recv(&mut self) -> futures::stream::Next<'_, UnboundedReceiver<EngineTask>> {
        self.0.next()
    }
}

/// The engine.
#[derive(Debug, Serialize, Deserialize)]
#[serde(default, rename = "engine")]
pub struct Engine {
    #[serde(rename = "config")]
    pub(crate) config: EngineConfigShared,
    #[serde(rename = "document")]
    pub document: Document,
    #[serde(rename = "store")]
    pub store: StrokeStore,
    #[serde(rename = "camera")]
    pub camera: Camera,
    #[serde(rename = "penholder")]
    pub penholder: PenHolder,

    #[cfg(feature = "ui")]
    #[serde(skip)]
    audioplayer: Option<crate::AudioPlayer>,
    #[serde(skip)]
    pub animation: Animation,
    // the task sender. Must not be modified, only cloned.
    #[serde(skip)]
    tasks_tx: EngineTaskSender,
    #[serde(skip)]
    tasks_rx: Option<EngineTaskReceiver>,
    // Background rendering
    #[serde(skip)]
    background_tile_image: Option<Image>,
    #[cfg(feature = "ui")]
    #[serde(skip)]
    background_rendernodes: Vec<gtk4::gsk::RenderNode>,
    // Origin indicator rendering
    #[serde(skip)]
    origin_indicator_image: Option<Image>,
    #[cfg(feature = "ui")]
    #[serde(skip)]
    origin_indicator_rendernode: Option<gtk4::gsk::RenderNode>,
    #[serde(skip)]
    loupe: Option<loupe::Loupe>,
    /// « matière · date » in a violet pill at the top right of every page, set from the file path.
    #[serde(skip)]
    pub page_title: Option<String>,
    /// Name of the file, for the notebook of events.
    #[serde(skip)]
    pub file_name: String,
    /// Since when the tip draws, and the area it covered.
    #[serde(skip)]
    stroke: Option<(Instant, Aabb)>,
    #[serde(skip)]
    follow: Option<Follow>,
    /// Left edge of the view, in document coordinates, before the view glided right along a line.
    #[serde(skip)]
    line_start: Option<f64>,
    /// The tip touched a side strip: no ink until it lifts.
    #[serde(skip)]
    edge_press: bool,
    /// Width of the bar over the right side of the view: the right strip lies just left of it.
    #[serde(skip)]
    pub edge_inset: f64,
}

/// The view gliding after a stroke that ended near the bottom or the right edge.
#[derive(Debug)]
struct Follow {
    left: na::Vector2<f64>,
    speed: f64,
    last: Instant,
    _ticks: crate::tasks::PeriodicTaskHandle,
}

impl Default for Engine {
    fn default() -> Self {
        let (tasks_tx, tasks_rx) = futures::channel::mpsc::unbounded::<EngineTask>();

        Self {
            config: EngineConfigShared(Arc::new(RwLock::new(EngineConfig::default()))),
            document: Document::default(),
            store: StrokeStore::default(),
            camera: Camera::default(),
            penholder: PenHolder::default(),

            #[cfg(feature = "ui")]
            audioplayer: None,
            animation: Animation::default(),
            tasks_tx: EngineTaskSender(tasks_tx),
            tasks_rx: Some(EngineTaskReceiver(tasks_rx)),
            background_tile_image: None,
            #[cfg(feature = "ui")]
            background_rendernodes: Vec::default(),
            origin_indicator_image: None,
            #[cfg(feature = "ui")]
            origin_indicator_rendernode: None,
            loupe: None,
            page_title: None,
            file_name: String::new(),
            stroke: None,
            follow: None,
            line_start: None,
            edge_press: false,
            edge_inset: 0.0,
        }
    }
}

/// From which part of the view height the page follows the writing, by how much of it,
/// how fast in screen pixels per second, and the width of the side strips, in % of the view width.
/// ~/.config/rnote-marge/remontee holds the four numbers, "88 20 60 5" when absent, or "aucune".
fn follow_setting() -> Option<(f64, f64, f64, f64)> {
    static SETTING: std::sync::OnceLock<Option<(f64, f64, f64, f64)>> =
        std::sync::OnceLock::new();
    *SETTING.get_or_init(|| {
        let text = std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join(".config/rnote-marge/remontee"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        if text.trim() == "aucune" {
            return None;
        }
        let mut numbers = text.split_whitespace().filter_map(|n| n.parse::<f64>().ok());
        let from = numbers.next().unwrap_or(88.0).clamp(10.0, 98.0);
        let by = numbers.next().unwrap_or(20.0).clamp(5.0, 90.0);
        let speed = numbers.next().unwrap_or(60.0).clamp(5.0, 20000.0);
        let strip = numbers.next().unwrap_or(5.0).clamp(1.0, 20.0);
        Some((from / 100.0, by / 100.0, speed, strip / 100.0))
    })
}

impl Engine {
    pub(crate) const STROKE_BOUNDS_INTERSECTION_TOLERANCE: f64 = 1e-3;

    pub fn install_config(
        &mut self,
        config: &EngineConfigShared,
        data_dir: Option<PathBuf>,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();

        let pen_sounds = config.read().pen_sounds;

        self.config = config.clone();
        self.set_pen_sounds(pen_sounds, data_dir);

        widget_flags |= self
            .penholder
            .reinstall_pen_current_style(&mut engine_view_mut!(self));
        widget_flags |= self.doc_resize_to_fit_content();
        widget_flags.redraw = true;
        widget_flags.refresh_ui = true;
        widget_flags
    }

    pub fn engine_tasks_tx(&self) -> EngineTaskSender {
        self.tasks_tx.clone()
    }

    pub fn take_engine_tasks_rx(&mut self) -> Option<EngineTaskReceiver> {
        self.tasks_rx.take()
    }

    /// Whether pen sounds are enabled.
    pub fn pen_sounds(&self) -> bool {
        self.config.read().pen_sounds
    }

    /// Enables/disables the pen sounds.
    ///
    /// If pen sound should be enabled, the pkg data dir must be provided.
    pub fn set_pen_sounds(&mut self, pen_sounds: bool, pkg_data_dir: Option<PathBuf>) {
        self.config.write().pen_sounds = pen_sounds;

        #[cfg(feature = "ui")]
        {
            if pen_sounds {
                if let Some(pkg_data_dir) = pkg_data_dir {
                    // Only create and init a new audioplayer if it does not already exist
                    if self.audioplayer.is_none() {
                        self.audioplayer = match crate::AudioPlayer::new_init(pkg_data_dir) {
                            Ok(audioplayer) => Some(audioplayer),
                            Err(e) => {
                                error!(
                                    "Creating a new audioplayer failed while enabling pen sounds, Err: {e:?}"
                                );
                                None
                            }
                        }
                    }
                }
            } else {
                self.audioplayer.take();
            }
        }
        #[cfg(not(feature = "ui"))]
        {
            let _ = pkg_data_dir;
        }
    }

    pub fn optimize_epd(&self) -> bool {
        self.config.read().optimize_epd
    }

    /// Takes a snapshot of the current state.
    pub fn take_snapshot(&self) -> EngineSnapshot {
        let mut store_history_entry = self.store.create_history_entry();

        // Remove all trashed strokes
        let trashed_keys = store_history_entry
            .trash_components
            .iter()
            .filter_map(|(key, trash_comp)| if trash_comp.trashed { Some(key) } else { None })
            .collect::<Vec<StrokeKey>>();

        for key in trashed_keys {
            Arc::make_mut(&mut store_history_entry.stroke_components).remove(key);
        }

        EngineSnapshot {
            document: self.document.extract_snapshot_data(),
            camera: self.camera.extract_snapshot_data(),
            stroke_components: Arc::clone(&store_history_entry.stroke_components),
            chrono_components: Arc::clone(&store_history_entry.chrono_components),
            chrono_counter: store_history_entry.chrono_counter,
        }
    }

    /// Imports an engine snapshot. A save file should always be loaded with this method.
    pub fn load_snapshot(&mut self, snapshot: EngineSnapshot) -> WidgetFlags {
        self.document = snapshot.document.extract_snapshot_data();
        self.camera = snapshot.camera.extract_snapshot_data();
        let mut widget_flags = self.store.import_from_snapshot(&snapshot)
            | self.doc_resize_autoexpand()
            | self.current_pen_update_state()
            | self.background_rendering_regenerate()
            | self.update_content_rendering_current_viewport();
        widget_flags.refresh_ui = true;
        widget_flags.view_modified = true;
        widget_flags
    }

    /// Records the current store state and saves it as a history entry.
    pub fn record(&mut self, now: Instant) -> WidgetFlags {
        self.store.record(now)
    }

    /// Update the state of the latest history entry with the current document state.
    pub fn update_latest_history_entry(&mut self, now: Instant) -> WidgetFlags {
        self.store.update_latest_history_entry(now)
    }

    /// Undo the latest changes.
    pub fn undo(&mut self, now: Instant) -> WidgetFlags {
        self.store.undo(now)
            | self.doc_resize_autoexpand()
            | self.current_pen_update_state()
            | self.update_rendering_current_viewport()
    }

    /// Redo the latest changes.
    pub fn redo(&mut self, now: Instant) -> WidgetFlags {
        self.store.redo(now)
            | self.doc_resize_autoexpand()
            | self.current_pen_update_state()
            | self.update_rendering_current_viewport()
    }

    pub fn can_undo(&self) -> bool {
        self.store.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.store.can_redo()
    }

    // Clears the entire engine.
    pub fn clear(&mut self) -> WidgetFlags {
        self.store.clear() | self.current_pen_update_state() | self.return_to_origin(None)
    }

    /// Handle a received task from tasks_rx.
    /// Returns [WidgetFlags] to indicate what needs to be updated in the UI.
    ///
    /// An example of how to use it:
    /// ```rust, ignore
    ///
    /// glib::spawn_future_local(clone!(@weak canvas, @weak appwindow => async move {
    ///    let mut task_rx = canvas.engine_mut().regenerate_channel();
    ///
    ///    loop {
    ///        if let Some(task) = task_rx.next().await {
    ///            let (widget_flags, quit) = canvas.engine_mut().handle_engine_task(task);
    ///            canvas.emit_handle_widget_flags(widget_flags);
    ///
    ///            if quit {
    ///                break;
    ///            }
    ///        }
    ///    }
    /// }));
    /// ```
    pub fn handle_engine_task(&mut self, task: EngineTask) -> (WidgetFlags, bool) {
        let mut widget_flags = WidgetFlags::default();
        let mut quit = false;

        match task {
            EngineTask::UpdateStrokeWithImages {
                key,
                images,
                image_scale,
            } => {
                if let Some(state) = self.store.render_comp_state(key) {
                    match state {
                        RenderCompState::Complete | RenderCompState::ForViewport(_) => {
                            // The rendering was already regenerated in the meantime,
                            // so we just discard the render task result
                        }
                        RenderCompState::BusyRenderingInTask => {
                            if (self.camera.image_scale()
                                - render_comp::RENDER_IMAGE_SCALE_TOLERANCE
                                ..self.camera.image_scale()
                                    + render_comp::RENDER_IMAGE_SCALE_TOLERANCE)
                                .contains(&image_scale)
                            {
                                // Only when the image scale is roughly the same as when the render task was started,
                                // the new images are considered valid and can replace the old.
                                self.store.replace_rendering_with_images(key, images);
                            }
                            widget_flags.redraw = true;
                        }
                        RenderCompState::Dirty => {
                            // If the state was flagged dirty in the meantime,
                            // it is expected that retriggering rendering will be handled elsewhere
                        }
                    }
                }
            }
            EngineTask::AppendImagesToStroke { key, images } => {
                self.store.append_rendering_images(key, images);
                widget_flags.redraw = true;
            }
            EngineTask::BlinkTypewriterCursor => {
                if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
                    typewriter.toggle_cursor_visibility();
                    widget_flags.redraw = true;
                }
            }
            EngineTask::Zoom(zoom) => {
                tracing::debug!(target: "mesure", "zoom net {zoom:.3}");
                widget_flags |= self.camera.zoom_temporarily_to(1.0) | self.camera.zoom_to(zoom);

                let all_strokes = self.store.stroke_keys_unordered();
                self.store.set_rendering_dirty_for_strokes(&all_strokes);
                widget_flags |= self.doc_resize_autoexpand()
                    | self.background_rendering_regenerate()
                    | self.update_rendering_current_viewport();
            }
            EngineTask::StrayDot(key) => {
                widget_flags |= self.trash_stray_dot(key);
            }
            EngineTask::Hold => {
                widget_flags |= self.hold_over(Instant::now());
            }
            EngineTask::Follow => {
                widget_flags |= self.follow_step();
            }
            EngineTask::Quit => {
                widget_flags |= self.set_active(false);
                quit = true;
            }
        }

        (widget_flags, quit)
    }

    fn hold_over(&mut self, now: Instant) -> WidgetFlags {
        match self.penholder.current_pen_mut() {
            Pen::Brush(brush) => brush.hold_over(now, &mut engine_view_mut!(self)),
            _ => WidgetFlags::default(),
        }
    }

    fn trash_stray_dot(&mut self, key: StrokeKey) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if self.store.trashed(key) != Some(false) {
            return widget_flags;
        }
        let Some(Stroke::BrushStroke(dot)) = self.store.get_stroke_ref(key) else {
            return widget_flags;
        };
        let p = dot.path.start.pos;
        let r = crate::pens::Brush::STRAY_RADIUS;
        let area = Aabb::new(na::point![p.x - r, p.y - r], na::point![p.x + r, p.y + r]);
        let near = |seg: (na::Vector2<f64>, na::Vector2<f64>)| {
            let (a, b) = seg;
            let ab = b - a;
            let t = if ab.norm_squared() > 0.0 {
                ((p - a).dot(&ab) / ab.norm_squared()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (a + ab * t - p).norm() < r
        };
        let inked = self
            .store
            .stroke_keys_as_rendered_intersecting_bounds(area)
            .into_iter()
            .filter(|k| *k != key)
            .any(|k| match self.store.get_stroke_ref(k) {
                Some(Stroke::BrushStroke(other)) => {
                    let pts: Vec<na::Vector2<f64>> = std::iter::once(other.path.start.pos)
                        .chain(other.path.segments.iter().map(|s| s.end().pos))
                        .collect();
                    let (lo, hi) = pts.iter().fold((pts[0], pts[0]), |(lo, hi), q| {
                        (lo.inf(q), hi.sup(q))
                    });
                    (hi - lo).norm() >= crate::pens::Brush::DOT_SIZE
                        && (pts.len() == 1 && near((pts[0], pts[0]))
                            || pts.windows(2).any(|w| near((w[0], w[1]))))
                }
                Some(_) => true,
                None => false,
            });
        if !inked {
            self.store.set_trashed(key, true);
            widget_flags |= self.store.record(Instant::now());
            widget_flags.store_modified = true;
            widget_flags.redraw = true;
        }
        widget_flags
    }

    /// Handle a pen event.
    pub fn handle_pen_event(
        &mut self,
        event: PenEvent,
        pen_mode: Option<PenMode>,
        now: Instant,
    ) -> (EventPropagation, WidgetFlags) {
        // a mouse that only hovers also sends Up events: only the end of a stroke counts
        let writing = self.penholder.current_pen_progress() == PenProgress::InProgress;
        let lifted = match &event {
            PenEvent::Up { element, .. } if writing => Some(element.pos),
            _ => None,
        };
        let hover = match &event {
            PenEvent::Proximity { element, .. } | PenEvent::Up { element, .. } if !writing => {
                Some(element.pos)
            }
            _ => None,
        };
        let style = self.penholder.current_pen_style_w_override(&engine_view!(self));
        let brush = style == PenStyle::Brush;
        // the view follows the stylus only, never the mouse
        let stylus = brush && pen_mode == Some(PenMode::Pen);
        if self.edge_press {
            match event {
                PenEvent::Down { .. } => return (EventPropagation::Stop, WidgetFlags::default()),
                PenEvent::Up { .. } | PenEvent::Cancel => {
                    self.edge_press = false;
                    return (EventPropagation::Stop, WidgetFlags::default());
                }
                _ => {}
            }
        } else if let PenEvent::Down { element, .. } = &event
            && stylus
            && !writing
            && self.side_strip(element.pos)
        {
            self.edge_press = true;
            return (EventPropagation::Stop, WidgetFlags::default());
        }
        if let PenEvent::Down { element, .. } = &event {
            let p = na::Point2::from(element.pos);
            match &mut self.stroke {
                Some((_, area)) if writing => area.take_point(p),
                stroke => *stroke = Some((now, Aabb::new(p, p))),
            }
        }
        let loupe_event = (brush && self.loupe.is_some()).then(|| event.clone());
        // the page stops gliding as soon as the tip touches it again
        let stopped = matches!(event, PenEvent::Down { .. }) && self.follow.take().is_some();
        let (propagation, mut widget_flags) =
            self.penholder
                .handle_pen_event(event, pen_mode, now, &mut engine_view_mut!(self));
        if lifted.is_some()
            && let Some((start, area)) = self.stroke.take()
        {
            carnet::note(
                "trait",
                vec![
                    ("f", self.file_name.as_str().into()),
                    ("outil", format!("{style:?}").to_lowercase().into()),
                    ("stylet", (pen_mode == Some(PenMode::Pen)).into()),
                    ("x", area.mins.x.round().into()),
                    ("y", area.mins.y.round().into()),
                    ("l", area.extents().x.round().into()),
                    ("h", area.extents().y.round().into()),
                    ("ms", (now.duration_since(start).as_millis() as u64).into()),
                ],
            );
        }
        if stopped {
            widget_flags |= self.update_rendering_current_viewport();
        }
        if let Some(event) = loupe_event {
            widget_flags |= self.loupe_follow(&event);
        } else if let Some(pos) = lifted
            && stylus
        {
            widget_flags |= self.follow_writing(pos);
        } else if let Some(pos) = hover
            && stylus
        {
            self.line_return(pos);
        }
        (propagation, widget_flags)
    }

    /// The tip touching a side strip of the view, where the page goes on that way, writes nothing:
    /// the view glides right, or back left (to the start of the line when it glided right before).
    fn side_strip(&mut self, pos: na::Vector2<f64>) -> bool {
        let Some((_, by, _, strip)) = follow_setting() else {
            return false;
        };
        let zoom = self.camera.total_zoom();
        let size = self.camera.size();
        let offset = self.camera.offset();
        let x = pos[0] * zoom - offset[0];
        let right_room = (self.document.x + self.document.width) * zoom - (offset[0] + size[0]);
        let left_room = offset[0] - self.document.x * zoom;
        if x >= size[0] * (1.0 - strip) - self.edge_inset && right_room > 1.0 {
            self.line_start.get_or_insert(offset[0] / zoom);
            self.glide(na::vector![(size[0] * by).min(right_room), 0.0], "bord_droit");
            true
        } else if x <= size[0] * strip && left_room > 1.0 {
            let back = match self.line_start.take() {
                Some(start) if start * zoom - offset[0] < -1.0 => start * zoom - offset[0],
                _ => -(size[0] * by).min(left_room),
            };
            self.glide(na::vector![back, 0.0], "bord_gauche");
            true
        } else {
            false
        }
    }

    /// When a stroke ends near the bottom edge of the view, the page glides up;
    /// in the right strip, the view glides right along the line, as long as the page goes on.
    fn follow_writing(&mut self, pos: na::Vector2<f64>) -> WidgetFlags {
        let Some((from, by, _, strip)) = follow_setting() else {
            return WidgetFlags::default();
        };
        let zoom = self.camera.total_zoom();
        let size = self.camera.size();
        let offset = self.camera.offset();
        let on_screen = pos * zoom - offset;
        let mut glide = na::Vector2::zeros();
        if on_screen[1] >= size[1] * from {
            glide[1] = size[1] * by;
        }
        let room = (self.document.x + self.document.width) * zoom - (offset[0] + size[0]);
        if on_screen[0] >= size[0] * (1.0 - strip) - self.edge_inset && room > 1.0 {
            glide[0] = (size[0] * by).min(room);
            self.line_start.get_or_insert(offset[0] / zoom);
        }
        self.glide(glide, "suit_ecriture");
        WidgetFlags::default()
    }

    /// The pen hovering at the left edge after the view glided right: back to the start of the line.
    fn line_return(&mut self, pos: na::Vector2<f64>) {
        let Some(start) = self.line_start else {
            return;
        };
        let Some((_, _, _, strip)) = follow_setting() else {
            return;
        };
        let zoom = self.camera.total_zoom();
        let offset = self.camera.offset();
        if pos[0] * zoom - offset[0] > self.camera.size()[0] * strip {
            return;
        }
        self.line_start = None;
        let back = start * zoom - offset[0];
        if back < -1.0 {
            self.glide(na::vector![back, 0.0], "retour_ligne");
        }
    }

    fn glide(&mut self, glide: na::Vector2<f64>, cause: &'static str) {
        let Some((_, _, speed, _)) = follow_setting() else {
            return;
        };
        if glide == na::Vector2::zeros() {
            return;
        }
        carnet::note(
            "vue_glisse",
            vec![
                ("cause", cause.into()),
                ("dx", glide.x.round().into()),
                ("dy", glide.y.round().into()),
                ("vitesse", speed.into()),
                ("bord", self.edge_inset.round().into()),
                ("deja", self.follow.is_some().into()),
            ],
        );
        // a second press while the view still glides the same way adds to it
        let glide = match self.follow.take() {
            Some(f) if f.left.dot(&glide) > 0.0 => f.left + glide,
            _ => glide,
        };
        let tasks_tx = self.tasks_tx.clone();
        let tick = move || {
            tasks_tx.send(EngineTask::Follow);
            crate::tasks::PeriodicTaskResult::Continue
        };
        self.follow = Some(Follow {
            left: glide,
            speed,
            last: Instant::now(),
            _ticks: crate::tasks::PeriodicTaskHandle::new(tick, Self::FOLLOW_TICK),
        });
    }

    const FOLLOW_TICK: std::time::Duration = std::time::Duration::from_millis(16);

    fn follow_step(&mut self) -> WidgetFlags {
        let Some(follow) = self.follow.as_mut() else {
            return WidgetFlags::default();
        };
        let now = Instant::now();
        let distance = follow.left.norm();
        let length = (follow.speed * now.duration_since(follow.last).as_secs_f64()).min(distance);
        let step = follow.left * (length / distance);
        follow.last = now;
        follow.left -= step;
        let done = follow.left.norm() < 0.5;
        let offset = self.camera.offset();
        let mut widget_flags = self.camera_set_offset_expand(offset + step);
        // done, or the edge of the document is reached
        if done || (self.camera.offset() - offset).dot(&step) < step.norm_squared() * 0.5 {
            self.follow = None;
            widget_flags |= self.update_rendering_current_viewport();
        }
        widget_flags
    }

    /// Handle a pressed shortcut key.
    pub fn handle_pressed_shortcut_key(
        &mut self,
        shortcut_key: ShortcutKey,
        now: Instant,
    ) -> (EventPropagation, WidgetFlags) {
        self.penholder
            .handle_pressed_shortcut_key(shortcut_key, now, &mut engine_view_mut!(self))
    }

    /// Change the pen style.
    pub fn change_pen_style(&mut self, new_style: PenStyle) -> WidgetFlags {
        self.penholder
            .change_style(new_style, &mut engine_view_mut!(self))
    }

    /// Change the pen style (temporary) override.
    pub fn change_pen_style_override(
        &mut self,
        new_style_override: Option<PenStyle>,
    ) -> WidgetFlags {
        self.penholder
            .change_style_override(new_style_override, &mut engine_view_mut!(self))
    }

    /// Change the pen mode. Relevant for stylus input.
    pub fn change_pen_mode(&mut self, pen_mode: PenMode) -> WidgetFlags {
        self.penholder
            .change_pen_mode(pen_mode, &mut engine_view_mut!(self))
    }

    /// Reinstall the pen in the current style.
    pub fn reinstall_pen_current_style(&mut self) -> WidgetFlags {
        self.penholder
            .reinstall_pen_current_style(&mut engine_view_mut!(self))
    }

    /// Set the engine active or inactive.
    pub fn set_active(&mut self, active: bool) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if active {
            widget_flags |= self.reinstall_pen_current_style()
                | self.background_rendering_regenerate()
                | self.update_content_rendering_current_viewport();
            widget_flags.view_modified = true;
        } else {
            widget_flags |= self.clear_rendering() | self.penholder.deinit_current_pen();
        }
        widget_flags
    }

    /// Generate bounds for each page on the document which contains content.
    pub fn pages_bounds_w_content(&self, split_order: SplitOrder) -> Vec<Aabb> {
        let doc_bounds = self.document.bounds();
        let keys = self.store.stroke_keys_as_rendered();

        let strokes_bounds = self.store.strokes_bounds(&keys);

        let pages_bounds = doc_bounds
            .split_extended_origin_aligned(self.document.config.format.size(), split_order)
            .into_iter()
            .filter(|page_bounds| {
                // Filter the pages out that don't intersect with any stroke
                strokes_bounds.iter().any(|stroke_bounds| {
                    stroke_bounds.intersects_w_tolerance(
                        page_bounds,
                        Self::STROKE_BOUNDS_INTERSECTION_TOLERANCE,
                    )
                })
            })
            .collect::<Vec<Aabb>>();

        if pages_bounds.is_empty() {
            // If no page has content, return the origin page
            vec![Aabb::new(
                na::point![0.0, 0.0],
                self.document.config.format.size().into(),
            )]
        } else {
            pages_bounds
        }
    }

    /// Generates bounds which contain all pages on the doc with content, extended to fit the current format.
    pub fn bounds_w_content_extended(&self) -> Option<Aabb> {
        let pages_bounds = self.pages_bounds_w_content(SplitOrder::default());

        if pages_bounds.is_empty() {
            return None;
        }

        Some(
            pages_bounds
                .into_iter()
                .fold(Aabb::new_invalid(), |prev, next| prev.merged(&next)),
        )
    }

    /// First zoom temporarily and then permanently after a timeout.
    ///
    /// Repeated calls to this function reset the timeout.
    pub fn zoom_w_timeout(&mut self, zoom: f64) -> WidgetFlags {
        self.camera.zoom_w_timeout(zoom, self.tasks_tx.clone())
    }

    pub fn set_scale_factor(&mut self, scale_factor: f64) -> WidgetFlags {
        self.store
            .set_rendering_dirty_for_strokes(&self.store.stroke_keys_as_rendered());
        self.camera.set_scale_factor(scale_factor)
            | self.background_rendering_regenerate()
            | self.update_content_rendering_current_viewport()
    }

    /// Resizes the doc to the format and to fit all strokes.
    ///
    /// Background rendering then needs to be updated.
    pub fn doc_resize_to_fit_content(&mut self) -> WidgetFlags {
        let widget_flags = self
            .document
            .resize_to_fit_content(&self.store, &self.camera);
        widget_flags | self.update_rendering_current_viewport()
    }

    pub fn return_to_origin(&mut self, parent_width: Option<f64>) -> WidgetFlags {
        let zoom = self.camera.zoom();
        let new_offset = if let Some(parent_width) = parent_width {
            if self.document.config.format.width() * zoom <= parent_width {
                na::vector![
                    (self.document.config.format.width() * 0.5 * zoom) - parent_width * 0.5,
                    -Document::SHADOW_WIDTH * zoom
                ]
            } else {
                // If the zoomed format width is larger than the displayed surface, we zoom to a fixed origin
                na::vector![
                    -Document::SHADOW_WIDTH * zoom,
                    -Document::SHADOW_WIDTH * zoom
                ]
            }
        } else {
            na::vector![
                -Document::SHADOW_WIDTH * zoom,
                -Document::SHADOW_WIDTH * zoom
            ]
        };
        self.camera_set_offset_expand(new_offset)
    }

    /// Resize the doc when in autoexpanding layouts. called e.g. when finishing a new stroke.
    ///
    /// Background rendering then needs to be updated.
    pub fn doc_resize_autoexpand(&mut self) -> WidgetFlags {
        let widget_flags = self.document.resize_autoexpand(&self.store, &self.camera);
        widget_flags | self.update_rendering_current_viewport()
    }

    /// Expand the doc to the camera when in autoexpanding layouts. called e.g. when dragging with touch.
    ///
    /// Background and content rendering then need to be updated.
    pub fn doc_expand_autoexpand(&mut self) -> WidgetFlags {
        self.document.expand_autoexpand(&self.camera, &self.store)
    }

    /// Add a page to the document when in fixed size layout.
    ///
    /// Document layout must be set to fixed-size.
    /// Centers the view on the last written stroke.
    pub fn camera_to_last_stroke(&mut self) -> WidgetFlags {
        let Some(bounds) = self
            .store
            .keys_sorted_chrono()
            .into_iter()
            .rev()
            .find(|k| self.store.trashed(*k) == Some(false))
            .and_then(|k| self.store.get_stroke_ref(k))
            .map(rnote_compose::shapes::Shapeable::bounds)
        else {
            return WidgetFlags::default();
        };
        let offset = bounds.center().coords * self.camera.zoom() - self.camera.size() * 0.5;
        self.camera_set_offset_expand(offset) | self.update_rendering_current_viewport()
    }

    pub fn doc_add_page_fixed_size(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if self.document.add_page_fixed_size() {
            if self.document.config.layout == Layout::ContinuousVertical {
                let top = self.document.y + self.document.height - self.document.config.format.height();
                let x = self.camera.offset()[0];
                widget_flags |= self.camera_set_offset(na::vector![x, top * self.camera.zoom()]);
            }
            widget_flags |= self.update_rendering_current_viewport();
            widget_flags.resize = true;
        }
        widget_flags
    }

    /// Remove a page from the document when in fixed size layout.
    ///
    /// Document layout must be set to fixed-size.
    pub fn doc_remove_page_fixed_size(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if self.document.remove_page_fixed_size() {
            self.store.set_trashed_keys(
                &self
                    .store
                    .keys_below_y(self.document.y + self.document.height),
                true,
            );
            widget_flags |= self.record(Instant::now()) | self.update_rendering_current_viewport();
            widget_flags.resize = true;
        }
        widget_flags
    }

    /// Update the viewport offset of the camera, clamped to mins and maxs values depending on the document layout.
    ///
    /// Background and content rendering then need to be updated.
    pub fn camera_set_offset(&mut self, offset: na::Vector2<f64>) -> WidgetFlags {
        self.camera.set_offset(offset, &self.document)
    }

    /// Update the viewport offset of the camera, clamped to mins and maxs values depending on the document layout.
    ///
    /// Expands the document when in autoexpanding layouts.
    ///
    /// Background and content rendering then need to be updated.
    pub fn camera_set_offset_expand(&mut self, offset: na::Vector2<f64>) -> WidgetFlags {
        let widget_flags = self.camera.set_offset(offset, &self.document);
        widget_flags | self.doc_expand_autoexpand()
    }

    /// Update the viewport size of the camera.
    ///
    /// Background and content rendering then need to be updated.
    pub fn camera_set_size(&mut self, size: na::Vector2<f64>) -> WidgetFlags {
        self.camera.set_size(size)
    }

    /// The minimum and maximum surface bounds (document including overshoot) in surface coordinate space.
    pub fn camera_surface_mins_maxs(&self) -> (na::Vector2<f64>, na::Vector2<f64>) {
        self.camera.surface_mins_maxs(&self.document)
    }

    /// Update the current pen with the current engine state.
    ///
    /// Needs to be called when the engine state was changed outside of pen events.
    /// ( e.g. trash all strokes, set strokes selected, etc. )
    pub fn current_pen_update_state(&mut self) -> WidgetFlags {
        self.penholder
            .current_pen_update_state(&mut engine_view_mut!(self))
    }

    /// Fetch clipboard content from the current pen.
    #[allow(clippy::type_complexity)]
    pub fn fetch_clipboard_content(
        &self,
    ) -> oneshot::Receiver<anyhow::Result<(Vec<(Vec<u8>, String)>, WidgetFlags)>> {
        self.penholder.fetch_clipboard_content(&engine_view!(self))
    }

    /// Cut clipboard content from the current pen.
    #[allow(clippy::type_complexity)]
    pub fn cut_clipboard_content(
        &mut self,
    ) -> oneshot::Receiver<anyhow::Result<(Vec<(Vec<u8>, String)>, WidgetFlags)>> {
        self.penholder
            .cut_clipboard_content(&mut engine_view_mut!(self))
    }

    pub fn set_doc_layout(&mut self, layout: Layout) -> WidgetFlags {
        if self.document.config.layout != layout {
            self.document.config.layout = layout;
            self.doc_resize_to_fit_content()
        } else {
            self.doc_resize_autoexpand()
        }
    }

    pub fn select_all_strokes(&mut self) -> WidgetFlags {
        let widget_flags = self.change_pen_style(PenStyle::Selector);
        self.store
            .set_selected_keys(&self.store.stroke_keys_as_rendered(), true);
        widget_flags
            | self.current_pen_update_state()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn deselect_all_strokes(&mut self) -> WidgetFlags {
        let widget_flags = self.change_pen_style(PenStyle::Selector);
        self.store
            .set_selected_keys(&self.store.selection_keys_as_rendered(), false);
        widget_flags
            | self.current_pen_update_state()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn select_with_bounds(
        &mut self,
        bounds: Aabb,
        collision: SelectionCollision,
    ) -> WidgetFlags {
        let select = match collision {
            SelectionCollision::Contains => self.store.stroke_keys_as_rendered_in_bounds(bounds),
            SelectionCollision::Intersects => self
                .store
                .stroke_keys_as_rendered_intersecting_bounds(bounds),
        };
        self.store.set_selected_keys(&select, true);
        self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn duplicate_selection(&mut self) -> WidgetFlags {
        let new_selected = self.store.duplicate_selection();
        self.store.update_geometry_for_strokes(&new_selected);
        self.current_pen_update_state()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn trash_selection(&mut self) -> WidgetFlags {
        let selection_keys = self.store.selection_keys_as_rendered();
        self.store.set_trashed_keys(&selection_keys, true);
        self.current_pen_update_state()
            | self.doc_resize_autoexpand()
            | self.record(Instant::now())
            | self.update_rendering_current_viewport()
    }

    pub fn nothing_selected(&self) -> bool {
        self.store.selection_keys_unordered().is_empty()
    }

    pub fn change_selection_stroke_colors(&mut self, stroke_color: Color) -> WidgetFlags {
        self.store
            .change_stroke_colors(&self.store.selection_keys_as_rendered(), stroke_color)
            | self.record(Instant::now())
            | self.update_content_rendering_current_viewport()
    }

    pub fn change_selection_fill_colors(&mut self, fill_color: Color) -> WidgetFlags {
        self.store
            .change_fill_colors(&self.store.selection_keys_as_rendered(), fill_color)
            | self.record(Instant::now())
            | self.update_content_rendering_current_viewport()
    }

    pub fn invert_selection_colors(&mut self) -> WidgetFlags {
        self.store
            .invert_color_brightness(&self.store.selection_keys_as_rendered())
            | self.record(Instant::now())
            | self.update_content_rendering_current_viewport()
    }

    pub fn text_selection_change_style<F>(&mut self, modify_func: F) -> WidgetFlags
    where
        F: FnOnce(&mut TextStyle),
    {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |= typewriter
                .change_text_style_in_modifying_stroke(modify_func, &mut engine_view_mut!(self))
        }
        widget_flags
    }

    pub fn text_selection_remove_attributes(&mut self) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |=
                typewriter.remove_text_attributes_current_selection(&mut engine_view_mut!(self))
        }
        widget_flags
    }

    pub fn text_select_closest_word(&mut self) {
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            typewriter.select_closest_word(&mut engine_view_mut!(self))
        }
    }

    pub fn text_select_closest_line(&mut self) {
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            typewriter.select_closest_line(&mut engine_view_mut!(self))
        }
    }

    pub fn text_selection_toggle_attribute(
        &mut self,
        text_attribute: TextAttribute,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |= typewriter.toggle_text_attribute_current_selection(
                text_attribute,
                &mut engine_view_mut!(self),
            )
        }
        widget_flags
    }

    pub fn text_selection_add_attribute(&mut self, text_attribute: TextAttribute) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            widget_flags |= typewriter
                .add_text_attribute_current_selection(text_attribute, &mut engine_view_mut!(self))
        }
        widget_flags
    }

    pub fn text_change_color(&mut self, color: Color) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if let Pen::Typewriter(typewriter) = self.penholder.current_pen_mut() {
            if typewriter.selection_range().is_some() {
                widget_flags |= typewriter.replace_text_attribute_current_selection(
                    TextAttribute::TextColor(color),
                    &mut engine_view_mut!(self),
                )
            } else {
                widget_flags |= typewriter.change_text_style_in_modifying_stroke(
                    |style| style.color = color,
                    &mut engine_view_mut!(self),
                )
            }
        }
        widget_flags
    }

    /// Handle a requested animation frame.
    ///
    /// Can request another frame using `EngineViewMut#animation.claim_frame()`.
    pub fn handle_animation_frame(&mut self) {
        self.penholder
            .handle_animation_frame(&mut engine_view_mut!(self));
    }

    pub fn current_pen_style_w_override(&self) -> PenStyle {
        self.penholder
            .current_pen_style_w_override(&engine_view!(self))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rnote_compose::penpath::Element;
    use std::collections::HashSet;
    use std::time::Duration;

    struct Hand {
        engine: Engine,
        now: Instant,
    }

    impl Hand {
        fn new() -> Self {
            Self {
                engine: Engine::default(),
                now: Instant::now(),
            }
        }

        fn send(&mut self, p: (f64, f64), down: bool, ms: u64) {
            let element = Element::new(na::vector![p.0, p.1], 0.5);
            let modifier_keys = HashSet::new();
            let event = if down {
                PenEvent::Down { element, modifier_keys }
            } else {
                PenEvent::Up { element, modifier_keys }
            };
            let _ = self.engine.handle_pen_event(event, Some(PenMode::Pen), self.now);
            self.now += Duration::from_millis(ms);
        }

        /// Draws through the corners, each side slightly bent, tip still down at the end.
        fn draw(&mut self, corners: &[(f64, f64)]) -> (f64, f64) {
            self.send(corners[0], true, 8);
            for w in corners.windows(2) {
                let (dx, dy) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
                for i in 1..=20 {
                    let t = i as f64 / 20.0;
                    let bow = 0.02 * (std::f64::consts::PI * t).sin();
                    let p = (w[0].0 + dx * t - dy * bow, w[0].1 + dy * t + dx * bow);
                    self.send(p, true, 8);
                }
            }
            corners[corners.len() - 1]
        }

        /// The tip rests there, trembling, and the engine looks at it as its task would.
        fn rest(&mut self, p: (f64, f64), ms: u64) {
            for i in 0..ms / 10 {
                let shake = (i % 3) as f64 - 1.0;
                self.send((p.0 + shake, p.1 - shake), true, 10);
            }
            let _ = self.engine.hold_over(self.now);
        }

        fn stroke(&mut self, corners: &[(f64, f64)], rest: u64) {
            let end = self.draw(corners);
            self.rest(end, rest);
            self.send(end, false, 300);
        }

        fn paths(&self) -> Vec<Vec<na::Vector2<f64>>> {
            self.engine
                .store
                .stroke_keys_as_rendered()
                .into_iter()
                .filter_map(|k| match self.engine.store.get_stroke_ref(k) {
                    Some(Stroke::BrushStroke(b)) => Some(
                        std::iter::once(b.path.start.pos)
                            .chain(b.path.segments.iter().map(|s| s.end().pos))
                            .collect(),
                    ),
                    _ => None,
                })
                .collect()
        }

        fn texts(&self) -> usize {
            self.engine
                .store
                .stroke_keys_as_rendered()
                .into_iter()
                .filter(|k| {
                    matches!(self.engine.store.get_stroke_ref(*k), Some(Stroke::TextStroke(_)))
                })
                .count()
        }
    }

    /// How far the points stray from the line between the two ends.
    fn bend(pts: &[na::Vector2<f64>]) -> f64 {
        let (a, b) = (pts[0], pts[pts.len() - 1]);
        let n = na::vector![a.y - b.y, b.x - a.x].normalize();
        pts.iter().map(|p| (p - a).dot(&n).abs()).fold(0.0, f64::max)
    }

    const LINE: [(f64, f64); 2] = [(100.0, 100.0), (400.0, 130.0)];
    const ARROW: [(f64, f64); 3] = [(100.0, 300.0), (300.0, 300.0), (270.0, 285.0)];

    #[test]
    fn no_shape_without_a_two_second_rest() {
        for rest in [0, 500, 1800] {
            let mut hand = Hand::new();
            hand.stroke(&LINE, rest);
            assert!(bend(&hand.paths()[0]) > 0.3, "line, {rest} ms");

            let mut hand = Hand::new();
            hand.stroke(&[(100.0, 300.0), (300.0, 300.0)], 0);
            hand.stroke(&[(280.0, 285.0), (300.0, 300.0), (280.0, 315.0)], rest);
            assert!(hand.paths().iter().all(|p| bend(p) > 0.3), "arrow, {rest} ms");

            let mut hand = Hand::new();
            for side in [
                [(200.0, 100.0), (100.0, 300.0)],
                [(100.0, 300.0), (320.0, 300.0)],
                [(320.0, 300.0), (200.0, 100.0)],
            ] {
                hand.stroke(&side, rest);
            }
            assert_eq!(hand.texts(), 0, "triangle, {rest} ms");
        }
    }

    #[test]
    fn a_rest_makes_the_shape_before_the_tip_lifts() {
        let mut hand = Hand::new();
        let end = hand.draw(&LINE);
        hand.rest(end, 2100);
        let line = hand.paths();
        assert!(line.len() == 1 && bend(&line[0]) < 1e-6);
        // the tip still down, then lifting, adds nothing
        hand.send((450.0, 200.0), true, 8);
        hand.send((460.0, 210.0), false, 300);
        assert_eq!(hand.paths(), line);
        // the next stroke is drawn as usual
        hand.stroke(&[(100.0, 500.0), (300.0, 500.0)], 0);
        assert_eq!(hand.paths().len(), 2);
        // one undo for that stroke, one for the shape: the line as drawn
        let _ = hand.engine.undo(hand.now);
        let _ = hand.engine.undo(hand.now);
        assert!(hand.paths().len() == 1 && bend(&hand.paths()[0]) > 0.3);
    }

    /// The notebook gives back when and where each stroke was written, and which shapes were made.
    #[test]
    fn strokes_are_noted() {
        let dir = std::env::temp_dir().join(format!("carnet-{}", std::process::id()));
        unsafe { std::env::set_var("JOURNAUX_DOSSIER", &dir) };
        carnet::open("essai");
        let mut hand = Hand::new();
        hand.engine.file_name = String::from("essai.rnote");
        hand.stroke(&LINE, 0);
        hand.stroke(&LINE, 2100);

        let mut strokes = Vec::new();
        let mut shape = false;
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            let Some(Ok(file)) = std::fs::read_dir(dir.join("rnote")).ok().and_then(|mut d| d.next()) else {
                continue;
            };
            let text = std::fs::read_to_string(file.path()).unwrap();
            let lines: Vec<serde_json::Value> =
                text.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
            // the other tests write there too, without a file name
            strokes = lines.iter().filter(|l| l["d"]["f"] == "essai.rnote").cloned().collect();
            shape = lines.iter().any(|l| l["e"] == "forme" && l["d"]["genre"] == "droite");
            if strokes.len() == 2 && shape {
                break;
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(strokes.len() == 2 && shape, "{strokes:?}");
        let d = &strokes[0]["d"];
        assert_eq!((d["x"].as_f64(), d["y"].as_f64(), d["l"].as_f64()), (Some(100.0), Some(100.0), Some(300.0)));
        assert_eq!((d["outil"].as_str(), d["ms"].as_f64()), (Some("brush"), Some(168.0)));
        assert!(strokes[1]["d"]["ms"].as_f64() > Some(2100.0));
    }

    #[test]
    fn a_rest_makes_arrows_and_triangles() {
        let mut hand = Hand::new();
        hand.stroke(&[(100.0, 300.0), (300.0, 300.0)], 0);
        hand.stroke(&[(280.0, 285.0), (300.0, 300.0), (280.0, 315.0)], 2100);
        let paths = hand.paths();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().any(|p| bend(p) < 1e-6), "the shaft is straight");

        let mut hand = Hand::new();
        hand.stroke(&ARROW, 2100);
        // the head has its two barbs
        let below = hand.paths()[0].iter().map(|p| p.y).fold(0.0, f64::max);
        assert!(below > 305.0, "{below}");

        let mut hand = Hand::new();
        hand.stroke(&[(200.0, 100.0), (100.0, 300.0)], 0);
        hand.stroke(&[(100.0, 300.0), (320.0, 300.0)], 0);
        hand.stroke(&[(320.0, 300.0), (200.0, 100.0)], 2100);
        assert_eq!(hand.texts(), 3);
        assert!(hand.paths().iter().all(|p| bend(p) < 1e-6));
    }

    #[test]
    fn a_rest_on_handwriting_keeps_the_ink_coming() {
        let mut hand = Hand::new();
        let wave = [(100.0, 100.0), (130.0, 180.0), (160.0, 100.0), (190.0, 180.0)];
        let end = hand.draw(&wave);
        hand.rest(end, 2500);
        hand.draw(&[end, (220.0, 100.0), (250.0, 180.0)]);
        hand.send((250.0, 180.0), false, 300);
        let paths = hand.paths();
        assert_eq!(paths.len(), 1);
        let right = paths[0].iter().map(|p| p.x).fold(0.0, f64::max);
        assert!(right > 248.0, "{right}");
    }
}
