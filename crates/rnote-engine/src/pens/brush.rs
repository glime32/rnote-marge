// Imports
use super::PenBehaviour;
use super::PenStyle;
use super::pensconfig::brushconfig::BrushStyle;
use crate::carnet;
use crate::engine::{EngineTask, EngineView, EngineViewMut};
use crate::store::StrokeKey;
use crate::strokes::BrushStroke;
use crate::strokes::Stroke;
use crate::strokes::TextStroke;
use crate::strokes::textstroke::TextStyle;
use crate::{DrawableOnDoc, WidgetFlags};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use piet::RenderContext;
use rnote_compose::Constraints;
use rnote_compose::Style;
use rnote_compose::builders::buildable::{Buildable, BuilderCreator, BuilderProgress};
use rnote_compose::builders::{
    PenPathBuilderType, PenPathCurvedBuilder, PenPathModeledBuilder, PenPathSimpleBuilder,
};
use rnote_compose::eventresult::{EventPropagation, EventResult};
use rnote_compose::penevent::{PenEvent, PenProgress};
use rnote_compose::penpath::{Element, PenPath, Segment};
use std::time::{Duration, Instant};

type Seg = (na::Vector2<f64>, na::Vector2<f64>);

#[derive(Debug)]
enum BrushState {
    Idle,
    Drawing {
        path_builder: Box<dyn Buildable<Emit = Segment>>,
        current_stroke_key: StrokeKey,
        preview_style: Style,
    },
    // the stroke became a shape under the resting tip: nothing is drawn until it lifts
    Held,
}

#[derive(Debug)]
pub struct Brush {
    state: BrushState,
    // tiny strokes that may be the tip bouncing before the next stroke
    dots: Vec<(StrokeKey, na::Vector2<f64>, Instant)>,
    last_end: Option<(na::Vector2<f64>, Instant)>,
    // the last stroke, which may be the shaft of an arrow whose head comes next
    shaft: Option<(StrokeKey, Instant)>,
    // the last strokes in a row that are nearly straight: three may close a triangle
    sides: Vec<(StrokeKey, Instant)>,
    // where the tip rests, and since when
    still: Option<(na::Vector2<f64>, Instant)>,
    // an EngineTask::Hold is on its way
    hold_waiting: bool,
    // the last positions of the tip, to draw a bit ahead of it where it is going
    trace: Vec<(na::Vector2<f64>, Instant)>,
    // how far ahead, in seconds (0: no prediction)
    predict: f64,
}

impl Default for Brush {
    fn default() -> Self {
        Self {
            state: BrushState::Idle,
            dots: Vec::new(),
            last_end: None,
            shaft: None,
            sides: Vec::new(),
            still: None,
            hold_waiting: false,
            trace: Vec::new(),
            predict: Self::predict_ahead(
                std::env::var_os("HOME")
                    .map(|h| std::path::PathBuf::from(h).join(".config/rnote-marge/pointe"))
                    .and_then(|p| std::fs::read_to_string(p).ok())
                    .as_deref(),
            ),
        }
    }
}

impl PenBehaviour for Brush {
    fn init(&mut self, _engine_view: &EngineView) -> WidgetFlags {
        WidgetFlags::default()
    }

    fn deinit(&mut self) -> WidgetFlags {
        WidgetFlags::default()
    }

    fn style(&self) -> PenStyle {
        PenStyle::Brush
    }

    fn update_state(&mut self, _engine_view: &mut EngineViewMut) -> WidgetFlags {
        WidgetFlags::default()
    }

    fn handle_event(
        &mut self,
        event: PenEvent,
        now: Instant,
        engine_view: &mut EngineViewMut,
    ) -> (EventResult<PenProgress>, WidgetFlags) {
        let mut widget_flags = WidgetFlags::default();

        match (&self.state, &event) {
            (BrushState::Drawing { .. }, PenEvent::Down { element, .. }) => {
                self.trace.push((element.pos, now));
                if self.trace.len() > 16 {
                    self.trace.remove(0);
                }
                widget_flags.redraw = true;
            }
            _ => self.trace.clear(),
        }

        if let PenEvent::Down { element, .. } = &event
            && !matches!(self.state, BrushState::Held)
        {
            let radius = Self::STILL_PX / engine_view.camera.total_zoom();
            if matches!(self.state, BrushState::Idle)
                || self
                    .still
                    .is_none_or(|(pos, _)| (element.pos - pos).norm() > radius)
            {
                self.still = Some((element.pos, now));
            }
            if !self.hold_waiting {
                self.wait_hold(engine_view, Self::HOLD);
            }
        }

        let event_result = match (&mut self.state, event) {
            (BrushState::Idle, PenEvent::Down { element, .. }) => {
                if !element.filter_by_bounds(
                    engine_view
                        .document
                        .bounds()
                        .loosened(Self::INPUT_OVERSHOOT),
                ) {
                    #[cfg(feature = "ui")]
                    {
                        if engine_view.config.pens_config.brush_config.style == BrushStyle::Marker {
                            play_marker_sound(engine_view);
                        } else {
                            trigger_brush_sound(engine_view);
                        }
                    }

                    engine_view
                        .config
                        .pens_config
                        .brush_config
                        .new_style_seeds();

                    let bounced: Vec<StrokeKey> = self
                        .dots
                        .drain(..)
                        .filter(|(_, pos, t)| {
                            (element.pos - pos).norm() < Self::BOUNCE_RADIUS
                                && now.duration_since(*t) < Self::BOUNCE_TIME
                        })
                        .map(|(key, ..)| key)
                        .collect();
                    if !bounced.is_empty() {
                        engine_view.store.set_trashed_keys(&bounced, true);
                        widget_flags.redraw = true;
                    }

                    let preview_style = Self::get_preview_style(&engine_view.as_im());
                    let brushstroke =
                        Stroke::BrushStroke(BrushStroke::new(element, preview_style.clone()));

                    let current_stroke_key = engine_view.store.insert_stroke(
                        brushstroke,
                        Some(
                            engine_view
                                .config
                                .pens_config
                                .brush_config
                                .layer_for_current_options(),
                        ),
                    );

                    engine_view.store.regenerate_rendering_for_stroke(
                        current_stroke_key,
                        engine_view.camera.viewport(),
                        engine_view.camera.image_scale(),
                    );

                    self.state = BrushState::Drawing {
                        path_builder: new_builder(
                            engine_view.config.pens_config.brush_config.builder_type,
                            element,
                            now,
                        ),
                        current_stroke_key,
                        preview_style,
                    };

                    EventResult {
                        handled: true,
                        propagate: EventPropagation::Stop,
                        progress: PenProgress::InProgress,
                    }
                } else {
                    EventResult {
                        handled: false,
                        propagate: EventPropagation::Proceed,
                        progress: PenProgress::Idle,
                    }
                }
            }
            (BrushState::Idle, _) => EventResult {
                handled: false,
                propagate: EventPropagation::Proceed,
                progress: PenProgress::Idle,
            },
            (
                BrushState::Held,
                PenEvent::Down { .. } | PenEvent::KeyPressed { .. } | PenEvent::Text { .. },
            ) => EventResult {
                handled: true,
                propagate: EventPropagation::Stop,
                progress: PenProgress::InProgress,
            },
            (BrushState::Held, _) => {
                self.state = BrushState::Idle;
                if let Some((_, t)) = &mut self.shaft {
                    *t = now;
                }

                EventResult {
                    handled: true,
                    propagate: EventPropagation::Stop,
                    progress: PenProgress::Finished,
                }
            }
            (
                BrushState::Drawing {
                    current_stroke_key, ..
                },
                PenEvent::Cancel,
            ) => {
                if let Some(Stroke::BrushStroke(brushstroke)) =
                    engine_view.store.get_stroke_mut(*current_stroke_key)
                {
                    brushstroke.style = engine_view
                        .config
                        .pens_config
                        .brush_config
                        .style_for_current_options();
                }

                // Finish up the last stroke
                engine_view
                    .store
                    .update_geometry_for_stroke(*current_stroke_key);
                engine_view.store.regenerate_rendering_for_stroke_threaded(
                    engine_view.tasks_tx.clone(),
                    *current_stroke_key,
                    engine_view.camera.viewport(),
                    engine_view.camera.image_scale(),
                );
                widget_flags |= engine_view
                    .document
                    .resize_autoexpand(engine_view.store, engine_view.camera);

                self.state = BrushState::Idle;

                widget_flags |= engine_view.store.record(Instant::now());
                widget_flags.store_modified = true;

                EventResult {
                    handled: true,
                    propagate: EventPropagation::Stop,
                    progress: PenProgress::Finished,
                }
            }
            (
                BrushState::Drawing {
                    path_builder,
                    current_stroke_key,
                    ..
                },
                pen_event,
            ) => {
                let builder_result =
                    path_builder.handle_event(pen_event, now, Constraints::default());
                let handled = builder_result.handled;
                let propagate = builder_result.propagate;

                let progress = match builder_result.progress {
                    BuilderProgress::InProgress => {
                        #[cfg(feature = "ui")]
                        {
                            if engine_view.config.pens_config.brush_config.style
                                != BrushStyle::Marker
                            {
                                trigger_brush_sound(engine_view);
                            }
                        }

                        PenProgress::InProgress
                    }
                    BuilderProgress::EmitContinue(segments) => {
                        #[cfg(feature = "ui")]
                        {
                            if engine_view.config.pens_config.brush_config.style
                                != BrushStyle::Marker
                            {
                                trigger_brush_sound(engine_view);
                            }
                        }

                        let n_segments = segments.len();

                        if n_segments != 0 {
                            if let Some(Stroke::BrushStroke(brushstroke)) =
                                engine_view.store.get_stroke_mut(*current_stroke_key)
                            {
                                brushstroke.extend_w_segments(segments);
                                widget_flags.store_modified = true;
                            }

                            engine_view.store.append_rendering_last_segments(
                                engine_view.tasks_tx.clone(),
                                *current_stroke_key,
                                n_segments,
                                engine_view.camera.viewport(),
                                engine_view.camera.image_scale(),
                            );
                        }

                        PenProgress::InProgress
                    }
                    BuilderProgress::Finished(segments) => {
                        let n_segments = segments.len();

                        if n_segments != 0 {
                            if let Some(Stroke::BrushStroke(brushstroke)) =
                                engine_view.store.get_stroke_mut(*current_stroke_key)
                            {
                                brushstroke.extend_w_segments(segments);
                                widget_flags.store_modified = true;
                            }

                            engine_view.store.append_rendering_last_segments(
                                engine_view.tasks_tx.clone(),
                                *current_stroke_key,
                                n_segments,
                                engine_view.camera.viewport(),
                                engine_view.camera.image_scale(),
                            );
                        }

                        if let Some(Stroke::BrushStroke(brushstroke)) =
                            engine_view.store.get_stroke_mut(*current_stroke_key)
                        {
                            brushstroke.style = engine_view
                                .config
                                .pens_config
                                .brush_config
                                .style_for_current_options();
                        }

                        self.shaft = Self::note_stroke(
                            engine_view,
                            *current_stroke_key,
                            now,
                            &mut self.dots,
                            &mut self.last_end,
                        );
                        Self::note_side(engine_view, *current_stroke_key, now, &mut self.sides);

                        // Finish up the last stroke
                        engine_view
                            .store
                            .update_geometry_for_stroke(*current_stroke_key);
                        engine_view.store.regenerate_rendering_for_stroke_threaded(
                            engine_view.tasks_tx.clone(),
                            *current_stroke_key,
                            engine_view.camera.viewport(),
                            engine_view.camera.image_scale(),
                        );
                        widget_flags |= engine_view
                            .document
                            .resize_autoexpand(engine_view.store, engine_view.camera);

                        self.state = BrushState::Idle;

                        widget_flags |= engine_view.store.record(Instant::now());
                        widget_flags.store_modified = true;

                        PenProgress::Finished
                    }
                };

                EventResult {
                    handled,
                    propagate,
                    progress,
                }
            }
        };

        (event_result, widget_flags)
    }
}

impl DrawableOnDoc for Brush {
    fn bounds_on_doc(&self, engine_view: &EngineView) -> Option<Aabb> {
        let style = engine_view
            .config
            .pens_config
            .brush_config
            .style_for_current_options();

        match &self.state {
            BrushState::Idle | BrushState::Held => None,
            BrushState::Drawing { path_builder, .. } => {
                let bounds = path_builder.bounds(&style, engine_view.camera.zoom());
                match self.prediction(engine_view.camera.total_zoom()) {
                    Some((a, b)) => {
                        let tip = Aabb::new(a.inf(&b).into(), a.sup(&b).into())
                            .loosened(style.stroke_width());
                        Some(bounds.map_or(tip, |bounds| bounds.merged(&tip)))
                    }
                    None => bounds,
                }
            }
        }
    }

    fn draw_on_doc(
        &self,
        cx: &mut piet_cairo::CairoRenderContext,
        engine_view: &EngineView,
    ) -> anyhow::Result<()> {
        cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;

        match &self.state {
            BrushState::Idle | BrushState::Held => {}
            BrushState::Drawing {
                path_builder,
                preview_style,
                ..
            } => {
                match engine_view.config.pens_config.brush_config.style {
                    BrushStyle::Marker => {
                        // Don't draw the marker, as the pen would render on top of other strokes, while the stroke itself would render underneath them.
                    }
                    BrushStyle::Solid | BrushStyle::Textured => {
                        path_builder.draw_styled(
                            cx,
                            preview_style,
                            engine_view.camera.total_zoom(),
                        );
                        if let (Some((a, b)), Some(color)) = (
                            self.prediction(engine_view.camera.total_zoom()),
                            preview_style.stroke_color(),
                        ) {
                            cx.stroke_styled(
                                kurbo::Line::new((a[0], a[1]), (b[0], b[1])),
                                &piet::Color::from(color),
                                preview_style.stroke_width(),
                                &piet::StrokeStyle::new().line_cap(piet::LineCap::Round),
                            );
                        }
                    }
                }
            }
        }

        cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        Ok(())
    }
}

impl Brush {
    const INPUT_OVERSHOOT: f64 = 30.0;
    /// How far ahead the tip is drawn by default. 20 ms (24/11) showed: « prédit trop tôt ».
    const PREDICT_AHEAD: f64 = 0.008;
    /// At most this many screen pixels ahead, so a sudden turn leaves no visible tail.
    const PREDICT_MAX_PX: f64 = 8.0;
    /// Only when the tip keeps its direction: cosine between the last two moves.
    const PREDICT_STEADY: f64 = 0.94;

    /// ~/.config/rnote-marge/pointe : « aucune », or how many ms ahead (8 when there is no file).
    fn predict_ahead(setting: Option<&str>) -> f64 {
        match setting.map(str::trim) {
            None | Some("") => Self::PREDICT_AHEAD,
            Some("aucune") => 0.0,
            Some(ms) => ms
                .parse::<f64>()
                .map_or(Self::PREDICT_AHEAD, |ms| ms.clamp(0.0, 30.0) / 1000.0),
        }
    }

    /// The segment from the tip to where it should be `predict` seconds later, from its speed over the last 8 to 50 ms.
    fn prediction(&self, total_zoom: f64) -> Option<(na::Vector2<f64>, na::Vector2<f64>)> {
        if self.predict <= 0.0 {
            return None;
        }
        let (last, t) = *self.trace.last()?;
        let (old, t_old) = *self.trace.iter().rev().find(|(_, t_old)| {
            let dt = t.duration_since(*t_old).as_secs_f64();
            (0.008..0.050).contains(&dt)
        })?;
        let speed = (last - old) / t.duration_since(t_old).as_secs_f64();
        if let Some((older, _)) = self
            .trace
            .iter()
            .rev()
            .find(|(_, t_older)| t_old.duration_since(*t_older).as_secs_f64() >= 0.008)
        {
            let (now_move, before) = (last - old, old - older);
            if now_move.dot(&before) < Self::PREDICT_STEADY * now_move.norm() * before.norm() {
                return None;
            }
        }
        let mut ahead = speed * self.predict;
        let max = Self::PREDICT_MAX_PX / total_zoom;
        if ahead.norm() > max {
            ahead *= max / ahead.norm();
        }
        (ahead.norm() * total_zoom > 0.5).then_some((last, last + ahead))
    }
    /// Strokes smaller than this, in document units, are dots.
    pub(crate) const DOT_SIZE: f64 = 4.0;
    /// A dot this close to where the next stroke starts, this soon before, is the tip bouncing.
    const BOUNCE_RADIUS: f64 = 6.0;
    const BOUNCE_TIME: Duration = Duration::from_millis(1500);
    /// A dot right where the previous stroke ended is the tip bouncing on lift.
    const BOUNCE_AFTER: Duration = Duration::from_millis(500);
    /// A dot with no ink this close is removed this long after it was made.
    pub(crate) const STRAY_RADIUS: f64 = 30.0;
    const STRAY_AFTER: Duration = Duration::from_secs(2);
    /// Shapes (line, circle, arrow, triangle) only come when the tip rests this long at the end
    /// of the stroke, without lifting.
    pub(crate) const HOLD: Duration = Duration::from_secs(2);
    /// The tip rests while it stays within this many screen pixels, about 1.3 mm.
    const STILL_PX: f64 = 8.0;
    /// Like Xournal++: a stroke whose points barely spread across its direction becomes a segment.
    /// Measured on my notes: 52 strokes out of 2131, all meant straight;
    /// parentheses start at an inertia of 0.019 and a sagitta of 0.067.
    const STRAIGHT_MIN_LEN: f64 = 90.0;
    const STRAIGHT_MAX_INERTIA: f64 = 0.015;
    const STRAIGHT_MAX_SAGITTA: f64 = 0.06;
    const CIRCLE_MAX_SPREAD: f64 = 0.12;
    /// Arrows, measured on my notes: a shaft then a « V » near its tip
    /// (↗ ↘), or one stroke hooking back at its end. Nothing else in 4274 strokes matches.
    const ARROW_MIN_LEN: f64 = 40.0;
    const ARROW_TIME: Duration = Duration::from_secs(3);
    const ARROW_BARB_ANGLE: f64 = 0.5;

    fn points(path: &PenPath) -> Vec<na::Vector2<f64>> {
        std::iter::once(path.start.pos)
            .chain(path.segments.iter().map(|s| s.end().pos))
            .collect()
    }

    fn extent(pts: &[na::Vector2<f64>]) -> f64 {
        let (lo, hi) = pts
            .iter()
            .fold((pts[0], pts[0]), |(lo, hi), p| (lo.inf(p), hi.sup(p)));
        (hi - lo).norm()
    }

    /// Corners of the stroke (Ramer-Douglas-Peucker).
    fn corners(pts: &[na::Vector2<f64>], eps: f64) -> Vec<na::Vector2<f64>> {
        let (a, b) = (pts[0], pts[pts.len() - 1]);
        let chord = b - a;
        let len = chord.norm().max(1e-9);
        let (i, d) = pts
            .iter()
            .enumerate()
            .skip(1)
            .take(pts.len().saturating_sub(2))
            .map(|(i, p)| (i, (chord.x * (a.y - p.y) - (a.x - p.x) * chord.y).abs() / len))
            .fold((0, 0.0), |m, x| if x.1 > m.1 { x } else { m });
        if pts.len() < 3 || d <= eps {
            return vec![a, b];
        }
        let mut left = Self::corners(&pts[..=i], eps);
        left.pop();
        left.extend(Self::corners(&pts[i..], eps));
        left
    }

    fn angle(a: na::Vector2<f64>, o: na::Vector2<f64>, b: na::Vector2<f64>) -> f64 {
        (a - o).angle(&(b - o)).to_degrees()
    }

    /// Shaft from `start` to `tip`, and a head of two equal barbs.
    fn arrow(
        start: na::Vector2<f64>,
        tip: na::Vector2<f64>,
        barb: f64,
        pressure: f64,
    ) -> (PenPath, PenPath) {
        let back = (start - tip).normalize() * barb;
        let turn = |a: f64| na::Rotation2::new(a) * back + tip;
        let mut shaft = PenPath::new(Element::new(start, pressure));
        shaft.segments.push(Segment::LineTo {
            end: Element::new(tip, pressure),
        });
        let mut head = PenPath::new(Element::new(turn(Self::ARROW_BARB_ANGLE), pressure));
        for p in [tip, turn(-Self::ARROW_BARB_ANGLE)] {
            head.segments.push(Segment::LineTo {
                end: Element::new(p, pressure),
            });
        }
        (shaft, head)
    }

    fn join(mut a: PenPath, b: PenPath) -> PenPath {
        a.segments.push(Segment::LineTo { end: b.start });
        a.segments.extend(b.segments);
        a
    }

    /// One stroke: a long straight part, then a short part going back at a sharp angle.
    fn one_stroke_arrow(pts: &[na::Vector2<f64>], size: f64) -> Option<(na::Vector2<f64>, na::Vector2<f64>, f64)> {
        if pts.len() < 5 || size < Self::ARROW_MIN_LEN {
            return None;
        }
        let c = Self::corners(pts, (0.08 * size).max(3.0));
        if !(3..=4).contains(&c.len()) {
            return None;
        }
        let rest: f64 = c.windows(2).skip(1).map(|w| (w[1] - w[0]).norm()).sum();
        let shaft = (c[1] - c[0]).norm();
        (shaft > 2.5 * rest && Self::angle(c[0], c[1], c[2]) < 60.0).then_some((c[0], c[1], rest))
    }

    /// The tip of a « V », if the stroke is one.
    fn v_tip(pts: &[na::Vector2<f64>], size: f64) -> Option<(na::Vector2<f64>, f64)> {
        let c = Self::corners(pts, (0.12 * size).max(2.0));
        if c.len() != 3 || !(15.0..=120.0).contains(&Self::angle(c[0], c[1], c[2])) {
            return None;
        }
        Some((c[1], ((c[0] - c[1]).norm() + (c[2] - c[1]).norm()) * 0.5))
    }

    fn wait_hold(&mut self, engine_view: &EngineViewMut, time: Duration) {
        self.hold_waiting = true;
        let tasks_tx = engine_view.tasks_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(time);
            tasks_tx.send(EngineTask::Hold);
        });
    }

    /// Makes the current stroke a shape if the tip has rested long enough and it looks like one.
    /// Otherwise the stroke goes on.
    pub(crate) fn hold_over(&mut self, now: Instant, engine_view: &mut EngineViewMut) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        self.hold_waiting = false;
        let BrushState::Drawing {
            current_stroke_key: key,
            ..
        } = self.state
        else {
            return widget_flags;
        };
        let Some((rest, since)) = self.still else {
            return widget_flags;
        };
        let left = Self::HOLD.saturating_sub(now.duration_since(since));
        if !left.is_zero() {
            self.wait_hold(engine_view, left);
            return widget_flags;
        }

        let radius = Self::STILL_PX / engine_view.camera.total_zoom();
        let final_style = engine_view
            .config
            .pens_config
            .brush_config
            .style_for_current_options();
        let Some(Stroke::BrushStroke(brushstroke)) = engine_view.store.get_stroke_mut(key) else {
            return widget_flags;
        };
        let drawn = brushstroke.clone();
        brushstroke.style = final_style;
        brushstroke.replace_path(Self::without_rest(drawn.path.clone(), rest, radius));

        let shapes = Self::shapes(engine_view, key, since, self.shaft);
        let mut sides = self.sides.clone();
        Self::note_side(engine_view, key, since, &mut sides);
        let triangle = Self::triangle_ahead(engine_view, since, &sides).is_some();
        let size = Self::extent(&Self::points(&drawn.path)).round();
        if shapes.is_empty() && !triangle {
            carnet::note("forme_aucune", vec![("taille", size.into()), ("cotes", sides.len().into())]);
            if let Some(Stroke::BrushStroke(brushstroke)) = engine_view.store.get_stroke_mut(key) {
                *brushstroke = drawn;
            }
            return widget_flags;
        }
        let genre = match shapes.as_slice() {
            _ if triangle => "triangle",
            [(_, path)] if path.segments.len() == 1 => "droite",
            [(_, path)] if path.segments.len() == 64 => "cercle",
            _ => "fleche",
        };
        let rested = now.duration_since(since).as_millis() as u64;
        carnet::note(
            "forme",
            vec![("genre", genre.into()), ("taille", size.into()), ("pause_ms", rested.into())],
        );

        // one undo gives back the strokes as drawn
        engine_view.store.update_geometry_for_stroke(key);
        widget_flags |= engine_view.store.record(Instant::now());
        self.shaft = (shapes.len() == 1).then_some((key, now));
        self.last_end = Some((rest, now));
        self.sides = sides;
        if triangle {
            Self::close_triangle(engine_view, since, &mut self.sides);
        } else {
            for (key, path) in shapes {
                Self::set_path(engine_view, key, path);
                engine_view.store.update_geometry_for_stroke(key);
                // not threaded, like the triangle
                engine_view.store.regenerate_rendering_for_stroke(
                    key,
                    engine_view.camera.viewport(),
                    engine_view.camera.image_scale(),
                );
            }
        }
        widget_flags |= engine_view
            .document
            .resize_autoexpand(engine_view.store, engine_view.camera);
        widget_flags |= engine_view.store.record(Instant::now());
        widget_flags.store_modified = true;
        widget_flags.redraw = true;
        self.state = BrushState::Held;
        widget_flags
    }

    /// The path up to where the tip came to rest, without its trembling there.
    fn without_rest(mut path: PenPath, rest: na::Vector2<f64>, radius: f64) -> PenPath {
        let pressure = path
            .segments
            .last()
            .map_or(path.start.pressure, |s| s.end().pressure);
        while path
            .segments
            .last()
            .is_some_and(|s| (s.end().pos - rest).norm() <= radius)
        {
            path.segments.pop();
        }
        path.segments.push(Segment::LineTo {
            end: Element::new(rest, pressure),
        });
        path
    }

    /// The strokes to redraw, with their new path: an arrow in one stroke, an arrow whose shaft
    /// is the previous stroke, a line or a circle. Empty when the stroke is none of them.
    fn shapes(
        engine_view: &EngineViewMut,
        key: StrokeKey,
        now: Instant,
        previous: Option<(StrokeKey, Instant)>,
    ) -> Vec<(StrokeKey, PenPath)> {
        let Some(Stroke::BrushStroke(brushstroke)) = engine_view.store.get_stroke_ref(key) else {
            return Vec::new();
        };
        let pts = Self::points(&brushstroke.path);
        let pressure = brushstroke.path.start.pressure;
        let size = Self::extent(&pts);
        if let Some((start, tip, barb)) = Self::one_stroke_arrow(&pts, size) {
            let (s, h) = Self::arrow(start, tip, barb, pressure);
            return vec![(key, Self::join(s, h))];
        }
        if let Some((pk, t)) = previous
            && !engine_view.store.trashed(pk).unwrap_or(true)
            && now.duration_since(t) < Self::ARROW_TIME
            && let Some((vertex, barb)) = Self::v_tip(&pts, size)
            && let Some(Stroke::BrushStroke(prev)) = engine_view.store.get_stroke_ref(pk)
        {
            let sp = Self::points(&prev.path);
            let len = Self::extent(&sp);
            let (a, b) = (sp[0], sp[sp.len() - 1]);
            let (start, tip) = if (vertex - b).norm() <= (vertex - a).norm() { (a, b) } else { (b, a) };
            if sp.len() >= 3
                && len >= Self::ARROW_MIN_LEN
                && size < 0.6 * len
                && (vertex - tip).norm() < 0.2 * len
                && Self::corners(&sp, (0.06 * len).max(3.0)).len() == 2
            {
                let (s, h) = Self::arrow(start, tip, barb, prev.path.start.pressure);
                return vec![(pk, s), (key, h)];
            }
        }
        if size < Self::STRAIGHT_MIN_LEN || pts.len() < 3 {
            return Vec::new();
        }
        let at = |p: na::Vector2<f64>| Element::new(p, pressure);
        let mut path;
        if Self::is_straight(&pts) {
            path = PenPath::new(at(pts[0]));
            path.segments.push(Segment::LineTo {
                end: at(pts[pts.len() - 1]),
            });
        } else if let Some((center, radius)) = Self::circle(&pts, size) {
            let around = |i: usize| {
                let a = std::f64::consts::TAU * i as f64 / 64.0;
                at(center + na::vector![a.cos(), a.sin()] * radius)
            };
            path = PenPath::new(around(0));
            path.segments
                .extend((1..=64).map(|i| Segment::LineTo { end: around(i) }));
        } else {
            return Vec::new();
        }
        vec![(key, path)]
    }

    /// Sides drawn in a row within this time may close a triangle.
    const TRIANGLE_TIME: Duration = Duration::from_secs(20);
    /// Where two sides meet, each may overshoot or fall short by this part of its length.
    /// Tuned on my triangles (hooked bases, bent sides, a side in two pieces):
    /// on 5396 runs of strokes, only real triangles close.
    const TRIANGLE_REACH: f64 = 0.35;
    const TRIANGLE_LETTER: f64 = 40.0;
    const SIDE_MIN_LEN: f64 = 60.0;
    /// How far the middle of a side may bend away from its axis, as a part of its length.
    const SIDE_MAX_BEND: f64 = 0.12;
    /// Two pieces of one side: almost the same direction, on the same line.
    const SIDE_PIECES_ANGLE: f64 = 12.0;
    const SIDE_PIECES_GAP: f64 = 0.15;

    /// The segment a hand-drawn side stands for, along its main axis from end to end,
    /// so that a hook at an end barely counts.
    fn fit_side(pts: &[na::Vector2<f64>]) -> Option<Seg> {
        if pts.len() < 3 {
            return None;
        }
        let mean = pts.iter().sum::<na::Vector2<f64>>() / pts.len() as f64;
        let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
        for p in pts {
            let d = p - mean;
            sxx += d.x * d.x;
            syy += d.y * d.y;
            sxy += d.x * d.y;
        }
        let a = 0.5 * (2.0 * sxy).atan2(sxx - syy);
        let axis = na::vector![a.cos(), a.sin()];
        let along: Vec<f64> = pts.iter().map(|p| (p - mean).dot(&axis)).collect();
        let lo = along.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = along.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let len = hi - lo;
        if len < Self::SIDE_MIN_LEN {
            return None;
        }
        let normal = na::vector![-axis.y, axis.x];
        let bend = pts
            .iter()
            .zip(&along)
            .filter(|(_, t)| **t >= lo + 0.1 * len && **t <= hi - 0.1 * len)
            .map(|(p, _)| (p - mean).dot(&normal).abs())
            .fold(0.0, f64::max);
        (bend <= Self::SIDE_MAX_BEND * len).then_some((mean + axis * lo, mean + axis * hi))
    }

    /// One side drawn in two pieces.
    fn join_sides(a: Seg, b: Seg) -> Option<Seg> {
        let (da, db) = (a.1 - a.0, b.1 - b.0);
        let (la, lb) = (da.norm(), db.norm());
        let cos = (da.dot(&db).abs() / (la * lb)).min(1.0);
        if cos.acos().to_degrees() > Self::SIDE_PIECES_ANGLE {
            return None;
        }
        let axis = da / la;
        let normal = na::vector![-axis.y, axis.x];
        if [b.0, b.1]
            .iter()
            .any(|p| (p - a.0).dot(&normal).abs() > Self::SIDE_PIECES_GAP * la.max(lb))
        {
            return None;
        }
        let ends = [a.0, a.1, b.0, b.1];
        let at = |p: &&na::Vector2<f64>| (*p - a.0).dot(&axis);
        let lo = ends.iter().min_by(|p, q| at(p).total_cmp(&at(q)))?;
        let hi = ends.iter().max_by(|p, q| at(p).total_cmp(&at(q)))?;
        Some((*lo, *hi))
    }

    /// A triangle closed by the last side, made of the recent sides: the strokes of each of
    /// its sides (one, or two pieces) and its corners.
    fn find_triangle(segs: &[Seg]) -> Option<(Vec<Vec<usize>>, [na::Vector2<f64>; 3])> {
        let last = segs.len().checked_sub(1)?;
        let mut cands: Vec<(Seg, Vec<usize>)> =
            (0..segs.len()).rev().map(|i| (segs[i], vec![i])).collect();
        for i in 0..segs.len() {
            for j in i + 1..segs.len() {
                if let Some(s) = Self::join_sides(segs[i], segs[j]) {
                    cands.push((s, vec![i, j]));
                }
            }
        }
        let n = cands.len();
        for a in 0..n {
            for b in a + 1..n {
                for c in b + 1..n {
                    let members: Vec<usize> = [a, b, c]
                        .iter()
                        .flat_map(|k| cands[*k].1.iter().copied())
                        .collect();
                    let mut unique = members.clone();
                    unique.sort_unstable();
                    unique.dedup();
                    if unique.len() != members.len() || !members.contains(&last) {
                        continue;
                    }
                    if let Some(corners) =
                        Self::triangle([cands[a].0, cands[b].0, cands[c].0])
                    {
                        return Some((
                            [a, b, c].iter().map(|k| cands[*k].1.clone()).collect(),
                            corners,
                        ));
                    }
                }
            }
        }
        None
    }

    fn note_side(
        engine_view: &EngineViewMut,
        key: StrokeKey,
        now: Instant,
        sides: &mut Vec<(StrokeKey, Instant)>,
    ) {
        let Some(Stroke::BrushStroke(brushstroke)) = engine_view.store.get_stroke_ref(key) else {
            return;
        };
        let pts = Self::points(&brushstroke.path);
        if Self::extent(&pts) < Self::DOT_SIZE {
            return;
        }
        sides.retain(|(_, t)| now.duration_since(*t) < Self::TRIANGLE_TIME);
        if Self::fit_side(&pts).is_some() {
            sides.push((key, now));
            if sides.len() > 4 {
                sides.remove(0);
            }
        } else {
            sides.clear();
        }
    }

    /// The corners of the triangle closed by three segments, each side touching the two
    /// others near its two ends.
    fn triangle(segs: [Seg; 3]) -> Option<[na::Vector2<f64>; 3]> {
        let cross = |a: na::Vector2<f64>, b: na::Vector2<f64>| a.x * b.y - a.y * b.x;
        let mut ends_used = [[false; 2]; 3];
        let mut corners = [na::Vector2::zeros(); 3];
        for (n, (i, j)) in [(0, 1), (1, 2), (2, 0)].into_iter().enumerate() {
            let (p, q) = (segs[i], segs[j]);
            let (dp, dq) = (p.1 - p.0, q.1 - q.0);
            let denom = cross(dp, dq);
            // sides closer than 15° are not a corner
            if denom.abs() < 0.26 * dp.norm() * dq.norm() {
                return None;
            }
            let corner = p.0 + dp * (cross(q.0 - p.0, dq) / denom);
            for (s, seg) in [(i, p), (j, q)] {
                let reach = Self::TRIANGLE_REACH * (seg.1 - seg.0).norm();
                let (d0, d1) = ((corner - seg.0).norm(), (corner - seg.1).norm());
                let end = usize::from(d1 < d0);
                if d0.min(d1) > reach || ends_used[s][end] {
                    return None;
                }
                ends_used[s][end] = true;
            }
            corners[n] = corner;
        }
        Some(corners)
    }

    /// The strokes of each side of the triangle the last sides close, its corners, its colour.
    #[allow(clippy::type_complexity)]
    fn triangle_ahead(
        engine_view: &EngineViewMut,
        now: Instant,
        sides: &[(StrokeKey, Instant)],
    ) -> Option<(Vec<Vec<StrokeKey>>, [na::Vector2<f64>; 3], Option<rnote_compose::Color>)> {
        let recent: Vec<StrokeKey> = sides
            .iter()
            .filter(|(k, t)| {
                now.duration_since(*t) < Self::TRIANGLE_TIME
                    && !engine_view.store.trashed(*k).unwrap_or(true)
            })
            .map(|(k, _)| *k)
            .collect();
        if recent.len() < 3 {
            return None;
        }
        let mut segs = Vec::new();
        let mut color = None;
        for key in &recent {
            let Some(Stroke::BrushStroke(b)) = engine_view.store.get_stroke_ref(*key) else {
                return None;
            };
            segs.push(Self::fit_side(&Self::points(&b.path))?);
            color = color.or(b.style.stroke_color());
        }
        let (parts, corners) = Self::find_triangle(&segs)?;
        let parts = parts
            .into_iter()
            .map(|p| p.into_iter().map(|i| recent[i]).collect())
            .collect();
        Some((parts, corners, color))
    }

    fn close_triangle(
        engine_view: &mut EngineViewMut,
        now: Instant,
        sides: &mut Vec<(StrokeKey, Instant)>,
    ) {
        let Some((parts, corners, color)) = Self::triangle_ahead(engine_view, now, sides) else {
            return;
        };
        sides.clear();
        // side i runs from the corner it shares with side i - 1 to the one with side i + 1;
        // a side in two pieces keeps the later one
        for (i, part) in parts.iter().enumerate() {
            let Some((key, older)) = part.split_last() else {
                continue;
            };
            for k in older {
                engine_view.store.set_trashed(*k, true);
            }
            let Some(Stroke::BrushStroke(b)) = engine_view.store.get_stroke_ref(*key) else {
                continue;
            };
            let pressure = b.path.start.pressure;
            let mut path = PenPath::new(Element::new(corners[(i + 2) % 3], pressure));
            path.segments.push(Segment::LineTo {
                end: Element::new(corners[i], pressure),
            });
            Self::set_path(engine_view, *key, path);
            engine_view.store.update_geometry_for_stroke(*key);
            // not threaded: the rendering of the stroke as drawn may still be on its way
            engine_view.store.regenerate_rendering_for_stroke(
                *key,
                engine_view.camera.viewport(),
                engine_view.camera.image_scale(),
            );
        }
        // A at the top, then B and C turning anticlockwise on the page
        let a = (0..3)
            .min_by(|x, y| corners[*x].y.total_cmp(&corners[*y].y))
            .unwrap_or(0);
        let (mut b, mut c) = (corners[(a + 1) % 3], corners[(a + 2) % 3]);
        let a = corners[a];
        let cross = (b - a).x * (c - a).y - (b - a).y * (c - a).x;
        if cross > 0.0 {
            std::mem::swap(&mut b, &mut c);
        }
        let center = (a + b + c) / 3.0;
        let size = Self::TRIANGLE_LETTER;
        let mut text_style = TextStyle::default();
        text_style.font_family = String::from("Noto Sans");
        text_style.font_size = size;
        text_style.color = color.unwrap_or(TextStyle::FONT_COLOR_DEFAULT);
        for (letter, corner) in [("A", a), ("B", b), ("C", c)] {
            let away = (corner - center).try_normalize(1e-9).unwrap_or(na::vector![0.0, -1.0]);
            let middle = corner + away * size * 0.8;
            let upper_left = middle - na::vector![0.33 * size, 0.68 * size];
            let text = TextStroke::new(String::from(letter), upper_left, text_style.clone());
            let key = engine_view.store.insert_stroke(Stroke::TextStroke(text), None);
            engine_view.store.regenerate_rendering_for_stroke(
                key,
                engine_view.camera.viewport(),
                engine_view.camera.image_scale(),
            );
        }
    }

    /// The eraser cuts a stroke between its points: a tidied line keeps one every
    /// `ERASE_STEP`, so it can be erased in part, not only as a whole.
    const ERASE_STEP: f64 = 3.0;

    fn dense(path: PenPath) -> PenPath {
        let mut out = PenPath::new(path.start);
        let mut prev = path.start;
        for segment in path.segments {
            let end = segment.end();
            let n = ((end.pos - prev.pos).norm() / Self::ERASE_STEP).ceil().max(1.0) as usize;
            out.segments.extend((1..=n).map(|i| {
                let t = i as f64 / n as f64;
                Segment::LineTo {
                    end: Element::new(
                        prev.pos + (end.pos - prev.pos) * t,
                        prev.pressure + (end.pressure - prev.pressure) * t,
                    ),
                }
            }));
            prev = end;
        }
        out
    }

    fn set_path(engine_view: &mut EngineViewMut, key: StrokeKey, path: PenPath) {
        if let Some(Stroke::BrushStroke(brushstroke)) = engine_view.store.get_stroke_mut(key) {
            *brushstroke = BrushStroke::from_penpath(Self::dense(path), brushstroke.style.clone());
        }
    }

    /// Drops the dot of a bouncing tip. Returns the stroke if it may be the shaft of an arrow.
    fn note_stroke(
        engine_view: &mut EngineViewMut,
        key: StrokeKey,
        now: Instant,
        dots: &mut Vec<(StrokeKey, na::Vector2<f64>, Instant)>,
        last_end: &mut Option<(na::Vector2<f64>, Instant)>,
    ) -> Option<(StrokeKey, Instant)> {
        let Some(Stroke::BrushStroke(brushstroke)) = engine_view.store.get_stroke_ref(key) else {
            return None;
        };
        let pts = Self::points(&brushstroke.path);
        let start = pts[0];

        if Self::extent(&pts) < Self::DOT_SIZE {
            if last_end.is_some_and(|(pos, t)| {
                (start - pos).norm() < Self::BOUNCE_RADIUS
                    && now.duration_since(t) < Self::BOUNCE_AFTER
            }) {
                engine_view.store.set_trashed(key, true);
                return None;
            }
            dots.retain(|(.., t)| now.duration_since(*t) < Self::BOUNCE_TIME);
            dots.push((key, start, now));
            let tasks_tx = engine_view.tasks_tx.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Self::STRAY_AFTER);
                tasks_tx.send(EngineTask::StrayDot(key));
            });
            return None;
        }
        *last_end = Some((pts[pts.len() - 1], now));
        Some((key, now))
    }

    /// A closed stroke whose points stay at nearly the same distance from its center.
    /// None of 2131 strokes qualifies, round letters are far smaller.
    fn circle(pts: &[na::Vector2<f64>], size: f64) -> Option<(na::Vector2<f64>, f64)> {
        if pts.len() < 8 || (pts[0] - pts[pts.len() - 1]).norm() > 0.25 * size {
            return None;
        }
        let center = pts.iter().sum::<na::Vector2<f64>>() / pts.len() as f64;
        let radii: Vec<f64> = pts.iter().map(|p| (p - center).norm()).collect();
        let mean = radii.iter().sum::<f64>() / radii.len() as f64;
        let var = radii.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / radii.len() as f64;
        (var.sqrt() <= Self::CIRCLE_MAX_SPREAD * mean).then_some((center, mean))
    }

    fn is_straight(pts: &[na::Vector2<f64>]) -> bool {
        let n = pts.len() as f64;
        let mean = pts.iter().sum::<na::Vector2<f64>>() / n;
        let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
        for p in pts {
            let d = p - mean;
            sxx += d.x * d.x;
            syy += d.y * d.y;
            sxy += d.x * d.y;
        }
        let trace = sxx + syy;
        if trace == 0.0 || 4.0 * (sxx * syy - sxy * sxy) / (trace * trace) > Self::STRAIGHT_MAX_INERTIA {
            return false;
        }
        let (start, end) = (pts[0], pts[pts.len() - 1]);
        let chord = end - start;
        let len = chord.norm();
        if len == 0.0 {
            return false;
        }
        let normal = na::vector![-chord.y, chord.x] / len;
        pts.iter()
            .all(|p| (p - start).dot(&normal).abs() <= len * Self::STRAIGHT_MAX_SAGITTA)
    }

    fn get_preview_style(engine_view: &EngineView) -> Style {
        let mut style = engine_view
            .config
            .pens_config
            .brush_config
            .style_for_current_options();

        if let Some(mut stroke_color) = style.stroke_color() {
            stroke_color.a = 1.0;
            style.set_stroke_color(stroke_color);
        }

        style
    }
}

#[cfg(feature = "ui")]
fn play_marker_sound(engine_view: &mut EngineViewMut) {
    if let Some(audioplayer) = engine_view.audioplayer {
        audioplayer.play_random_marker_sound();
    }
}

#[cfg(feature = "ui")]
fn trigger_brush_sound(engine_view: &mut EngineViewMut) {
    if let Some(audioplayer) = engine_view.audioplayer.as_mut() {
        audioplayer.trigger_random_brush_sound();
    }
}

fn new_builder(
    builder_type: PenPathBuilderType,
    element: Element,
    now: Instant,
) -> Box<dyn Buildable<Emit = Segment>> {
    match builder_type {
        PenPathBuilderType::Simple => Box::new(PenPathSimpleBuilder::start(element, now)),
        PenPathBuilderType::Curved => Box::new(PenPathCurvedBuilder::start(element, now)),
        PenPathBuilderType::Modeled => Box::new(PenPathModeledBuilder::start(element, now)),
    }
}

#[cfg(test)]
mod tests {
    use super::Brush;

    fn arc(sagitta: f64) -> Vec<na::Vector2<f64>> {
        (0..=40)
            .map(|i| {
                let t = i as f64 / 40.0;
                na::vector![t * 120.0, 4.0 * sagitta * 120.0 * t * (1.0 - t)]
            })
            .collect()
    }

    #[test]
    fn straight_lines_only() {
        assert!(Brush::is_straight(&arc(0.0)));
        assert!(Brush::is_straight(&arc(0.03)));
        assert!(!Brush::is_straight(&arc(0.08)));
        assert!(!Brush::is_straight(&arc(0.15)));
    }

    #[test]
    fn triangles_only() {
        let v = |x: f64, y: f64| na::vector![x, y];
        // a triangle drawn by hand: the left side goes past the top, the base past the right side
        let drawn = [
            (v(210.0, 60.0), v(163.0, 390.0)),
            (v(205.0, 80.0), v(355.0, 387.0)),
            (v(125.0, 420.0), v(427.0, 402.0)),
        ];
        let c = Brush::triangle(drawn).expect("a triangle");
        assert!((c[0] - v(207.0, 80.0)).norm() < 10.0, "{:?}", c);
        // two sides of a « Z », and three lines far apart, are no triangle
        assert!(
            Brush::triangle([
                (v(0.0, 0.0), v(200.0, 0.0)),
                (v(200.0, 0.0), v(0.0, 200.0)),
                (v(0.0, 200.0), v(200.0, 200.0)),
            ])
            .is_none()
        );
        assert!(
            Brush::triangle([
                (v(0.0, 0.0), v(100.0, 0.0)),
                (v(400.0, 0.0), v(400.0, 100.0)),
                (v(0.0, 400.0), v(100.0, 300.0)),
            ])
            .is_none()
        );
    }

    #[test]
    fn circles_only() {
        let round: Vec<_> = (0..=50)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / 50.0;
                na::vector![100.0 + 60.0 * a.cos(), 100.0 + 55.0 * a.sin()]
            })
            .collect();
        assert!(Brush::circle(&round, 160.0).is_some());
        assert!(Brush::circle(&arc(0.15), 120.0).is_none());
    }

    fn polyline(corners: &[(f64, f64)]) -> Vec<na::Vector2<f64>> {
        let mut pts = vec![na::vector![corners[0].0, corners[0].1]];
        for w in corners.windows(2) {
            let (a, b) = (na::vector![w[0].0, w[0].1], na::vector![w[1].0, w[1].1]);
            pts.extend((1..=10).map(|i| a + (b - a) * (i as f64 / 10.0)));
        }
        pts
    }

    #[test]
    fn arrows_only() {
        let hook = polyline(&[(0.0, 0.0), (60.0, -10.0), (50.0, -16.0)]);
        let (start, tip, _) = Brush::one_stroke_arrow(&hook, Brush::extent(&hook)).unwrap();
        assert_eq!((start, tip), (hook[0], hook[10]));
        let j = polyline(&[(0.0, 0.0), (0.0, 60.0), (-6.0, 66.0), (-14.0, 62.0)]);
        assert!(Brush::one_stroke_arrow(&j, Brush::extent(&j)).is_none());
        assert!(Brush::one_stroke_arrow(&arc(0.0), 120.0).is_none());
        let v = polyline(&[(-12.0, -2.0), (0.0, 0.0), (-4.0, 12.0)]);
        assert_eq!(Brush::v_tip(&v, Brush::extent(&v)).map(|t| t.0), Some(na::vector![0.0, 0.0]));
        assert!(Brush::v_tip(&arc(0.0), 120.0).is_none());
    }

    #[test]
    fn tip_ahead() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let mut brush = Brush { predict: 0.008, ..Brush::default() };
        assert!(brush.prediction(1.0).is_none());
        brush.trace = (0..5)
            .map(|i| (na::vector![i as f64 * 4.0, 0.0], t0 + Duration::from_millis(i * 4)))
            .collect();
        let (a, b) = brush.prediction(1.0).unwrap();
        assert_eq!(a, na::vector![16.0, 0.0]);
        assert!((b - na::vector![24.0, 0.0]).norm() < 1e-9);
        let (_, b) = brush.prediction(0.5).unwrap();
        assert!((b - na::vector![24.0, 0.0]).norm() < 1e-9);
        let (_, b) = brush.prediction(2.0).unwrap();
        assert!((b - na::vector![20.0, 0.0]).norm() < 1e-9);

        // a turn: nothing drawn ahead
        brush.trace[4].0 = na::vector![12.0, 4.0];
        assert!(brush.prediction(1.0).is_none());

        brush.predict = 0.0;
        assert!(brush.prediction(1.0).is_none());
        assert_eq!(Brush::predict_ahead(Some("aucune\n")), 0.0);
        assert_eq!(Brush::predict_ahead(Some("12")), 0.012);
        assert_eq!(Brush::predict_ahead(None), Brush::PREDICT_AHEAD);
    }

    #[test]
    fn tidied_lines_can_be_partly_erased() {
        use rnote_compose::penpath::{Element, PenPath, Segment};
        let mut line = PenPath::new(Element::new(na::vector![0.0, 0.0], 0.5));
        line.segments.push(Segment::LineTo { end: Element::new(na::vector![300.0, 0.0], 0.5) });
        let dense = Brush::dense(line);
        assert_eq!(dense.segments.len(), 100);
        assert!((dense.segments[0].end().pos - na::vector![3.0, 0.0]).norm() < 1e-9);
        assert_eq!(dense.segments[99].end().pos, na::vector![300.0, 0.0]);
    }
}
