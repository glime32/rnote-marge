//! Loupe d'écriture : une bande en bas de l'écran montre en grand un morceau de la feuille.
//! Ce qu'on écrit dans la bande est posé en petit sur la feuille, dans le cadre violet.

use super::Engine;
use crate::WidgetFlags;
use crate::drawable::DrawableOnDoc;
use crate::engine_view;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use piet::RenderContext;
use rnote_compose::penevent::PenEvent;

const BAND: f64 = 0.32;
const LINES: f64 = 2.0;
const ADVANCE_AT: f64 = 0.7;
const ADVANCE_BY: f64 = 0.5;
pub(crate) const FRAME_COLOR: piet::Color = piet::Color::rgba8(0x9b, 0x5d, 0xe5, 0xff);

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Loupe {
    target_mins: na::Vector2<f64>,
    stroke: Option<Aabb>,
}

impl Engine {
    pub fn loupe_active(&self) -> bool {
        self.loupe.is_some()
    }

    pub fn loupe_toggle(&mut self) -> WidgetFlags {
        if self.loupe.take().is_none() {
            let start = self.last_stroke_bounds().map_or_else(
                || {
                    let v = self.camera.viewport();
                    na::vector![v.mins[0], v.center()[1]]
                },
                |b| na::vector![b.maxs[0], b.center()[1]],
            );
            self.loupe_anchor(start);
        }
        let mut widget_flags = self.loupe_ensure_visible();
        widget_flags.redraw = true;
        widget_flags
    }

    /// The band, in surface coordinates.
    pub fn loupe_band(&self) -> Option<Aabb> {
        self.loupe?;
        let size = self.camera.size();
        let h = (size[1] * BAND).max(120.0).min(size[1]);
        Some(Aabb::new(
            na::point![0.0, size[1] - h],
            na::point![size[0], size[1]],
        ))
    }

    /// Where a point of the band lands on the document.
    pub fn loupe_surface_to_doc(&self, pos: na::Vector2<f64>) -> Option<na::Vector2<f64>> {
        let band = self.loupe_band()?;
        let target = self.loupe_target()?;
        Some(target.mins.coords + (pos - band.mins.coords) / self.loupe_scale(band))
    }

    fn spacing(&self) -> f64 {
        self.document.config.background.pattern_size[1].max(10.0)
    }

    fn loupe_scale(&self, band: Aabb) -> f64 {
        band.extents()[1] / (LINES * self.spacing())
    }

    fn loupe_target(&self) -> Option<Aabb> {
        let loupe = self.loupe?;
        let band = self.loupe_band()?;
        let size = band.extents() / self.loupe_scale(band);
        Some(Aabb::new(
            loupe.target_mins.into(),
            (loupe.target_mins + size).into(),
        ))
    }

    pub fn last_stroke_bounds(&self) -> Option<Aabb> {
        self.store
            .keys_sorted_chrono()
            .into_iter()
            .rev()
            .find(|k| self.store.trashed(*k) == Some(false))
            .and_then(|k| self.store.get_stroke_ref(k))
            .map(rnote_compose::shapes::Shapeable::bounds)
    }

    /// The ruled line under `y`, or the nearest multiple of the spacing without ruling.
    fn line_under(&self, y: f64) -> f64 {
        let sp = self.spacing();
        let page_h = self.document.config.format.height();
        match self.document.config.background.ruling() {
            Some(ruling) if page_h > 0.0 => {
                let top = (y / page_h).floor() * page_h;
                ruling
                    .line_offsets(page_h, sp)
                    .map(|o| top + o)
                    .find(|l| *l >= y)
                    .unwrap_or(top + page_h + ruling.header)
            }
            _ => (y / sp).ceil() * sp,
        }
    }

    /// Puts the frame so that its line passes under `pos`, starting at `pos.x`.
    fn loupe_anchor(&mut self, pos: na::Vector2<f64>) {
        let sp = self.spacing();
        let line = self.line_under(pos[1] - sp * 0.25);
        let x = pos[0].max(self.writing_left(pos[0]));
        self.loupe = Some(Loupe {
            target_mins: na::vector![x, line - sp * (LINES - 0.5)],
            stroke: None,
        });
    }

    fn page_left(&self, x: f64) -> f64 {
        let w = self.document.config.format.width();
        if w > 0.0 { (x / w).floor() * w } else { 0.0 }
    }

    pub fn writing_left(&self, x: f64) -> f64 {
        let margin = self
            .document
            .config
            .background
            .ruling()
            .map_or(0.0, |r| r.margin);
        self.page_left(x) + margin + self.spacing() * 0.15
    }

    /// Follows a stroke: inside the frame it moves on to the right when the writing gets near the end,
    /// and to the next line at the end of the page; outside, the frame goes right after the stroke.
    pub(crate) fn loupe_follow(&mut self, event: &PenEvent) -> WidgetFlags {
        let Some(loupe) = self.loupe.as_mut() else {
            return WidgetFlags::default();
        };
        match event {
            PenEvent::Down { element, .. } => {
                let p = element.pos.into();
                loupe.stroke = Some(match loupe.stroke {
                    Some(b) => b.merged(&Aabb::new(p, p)),
                    None => Aabb::new(p, p),
                });
                WidgetFlags::default()
            }
            PenEvent::Up { .. } => {
                let Some(stroke) = loupe.stroke.take() else {
                    return WidgetFlags::default();
                };
                let Some(target) = self.loupe_target() else {
                    return WidgetFlags::default();
                };
                if !stroke.intersects(&target) {
                    self.loupe_anchor(na::vector![stroke.maxs[0], stroke.center()[1]]);
                } else if stroke.maxs[0] > target.mins[0] + target.extents()[0] * ADVANCE_AT {
                    let w = target.extents()[0];
                    let page_right = self.page_left(target.mins[0]) + self.document.config.format.width();
                    let mut mins = target.mins.coords + na::vector![w * ADVANCE_BY, 0.0];
                    if mins[0] + w * ADVANCE_AT > page_right {
                        mins = na::vector![self.writing_left(target.mins[0]), mins[1] + self.spacing()];
                    }
                    if let Some(l) = self.loupe.as_mut() {
                        l.target_mins = mins;
                    }
                } else {
                    return WidgetFlags::default();
                }
                let mut widget_flags = self.loupe_ensure_visible();
                widget_flags.redraw = true;
                widget_flags
            }
            _ => WidgetFlags::default(),
        }
    }

    /// Keeps the frame above the band.
    fn loupe_ensure_visible(&mut self) -> WidgetFlags {
        let (Some(target), Some(band)) = (self.loupe_target(), self.loupe_band()) else {
            return WidgetFlags::default();
        };
        let on_surface = self.camera.transform_bounds(target);
        let size = self.camera.size();
        let free = band.mins[1];
        let mut offset = self.camera.offset();
        let mut moved = false;
        if on_surface.mins[1] < 0.0 || on_surface.maxs[1] > free - 8.0 {
            offset[1] += on_surface.mins[1] - free * 0.35;
            moved = true;
        }
        if on_surface.mins[0] < 0.0 || on_surface.maxs[0] > size[0] {
            offset[0] += on_surface.mins[0] - size[0] * 0.05;
            moved = true;
        }
        if !moved {
            return WidgetFlags::default();
        }
        self.camera_set_offset_expand(offset) | self.update_rendering_current_viewport()
    }

    /// Draws the frame and the band, the snapshot being in surface coordinates.
    #[cfg(feature = "ui")]
    pub(crate) fn draw_loupe_to_gtk_snapshot(&self, snapshot: &gtk4::Snapshot) -> anyhow::Result<()> {
        use crate::ext::GrapheneRectExt;
        use gtk4::{graphene, prelude::*};
        use rnote_compose::ext::AabbExt;

        let (Some(target), Some(band)) = (self.loupe_target(), self.loupe_band()) else {
            return Ok(());
        };
        let s = self.loupe_scale(band);
        let frame = self.camera.transform_bounds(target);

        let mut all = band.merged(&frame.loosened(2.0));
        all.ensure_positive();
        let cairo_cx = snapshot.append_cairo(&graphene::Rect::from_p2d_aabb(all.ceil()));
        let mut cx = piet_cairo::CairoRenderContext::new(&cairo_cx);
        let violet = FRAME_COLOR;

        cx.stroke(frame.to_kurbo_rect(), &violet, 1.5);

        cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        cx.clip(band.to_kurbo_rect());
        cx.fill(
            band.to_kurbo_rect(),
            &piet::Color::from(self.document.config.background.color),
        );
        cx.transform(
            kurbo::Affine::translate((band.mins[0], band.mins[1]))
                * kurbo::Affine::scale(s)
                * kurbo::Affine::translate((-target.mins[0], -target.mins[1])),
        );
        self.draw_loupe_ruling(&mut cx, target, s);
        self.store
            .draw_strokes_immediate(&mut cx, self.document.bounds(), target, self.camera.image_scale());
        self.penholder.draw_on_doc(&mut cx, &engine_view!(self))?;
        cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;

        cx.fill(
            kurbo::Rect::new(band.mins[0], band.mins[1], band.maxs[0], band.mins[1] + 2.0),
            &violet,
        );
        cx.finish().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        Ok(())
    }

    #[cfg(feature = "ui")]
    fn draw_loupe_ruling(&self, cx: &mut piet_cairo::CairoRenderContext, target: Aabb, s: f64) {
        let background = &self.document.config.background;
        let Some(ruling) = background.ruling() else {
            return;
        };
        let page_h = self.document.config.format.height();
        if page_h <= 0.0 {
            return;
        }
        let width = (ruling.line_width.max(0.5) * s).round().max(1.0) / s;
        let lines = piet::Color::from(background.pattern_color);
        let margin = piet::Color::from(ruling.margin_color);
        let sp = self.spacing();
        let first = (target.mins[1] / page_h).floor() as i64;
        let last = (target.maxs[1] / page_h).floor() as i64;
        for page in first..=last {
            let top = page as f64 * page_h;
            for o in ruling.line_offsets(page_h, sp) {
                let y = top + o;
                if y >= target.mins[1] - width && y <= target.maxs[1] + width {
                    cx.fill(
                        kurbo::Rect::new(target.mins[0], y - width * 0.5, target.maxs[0], y + width * 0.5),
                        &lines,
                    );
                }
            }
        }
        let mx = self.page_left(target.mins[0]) + ruling.margin;
        let w = self.document.config.format.width();
        for x in [mx, mx + w] {
            if x >= target.mins[0] && x <= target.maxs[0] {
                cx.fill(
                    kurbo::Rect::new(x - width * 0.5, target.mins[1], x + width * 0.5, target.maxs[1]),
                    &margin,
                );
            }
        }
    }
}
