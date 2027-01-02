//! Android 12+ Stretch Overscroll spring physics for `egui::ScrollArea`.
//!
//! When the user scrolls past the top or bottom boundary of a scrollable list,
//! the container smoothly stretches vertical spacing and edge pull using an
//! exponential resistance curve (`1 - exp(-k * pull)`) and springs back with
//! critically-damped physics — matching Android 12's `EdgeEffect` stretch feel.

use egui::{Id, ScrollArea, Ui};

use crate::theme::M3Colors;

#[derive(Clone, Copy, Debug, Default)]
struct OverscrollState {
    /// Positive = pulling past top edge, Negative = pulling past bottom edge.
    pull: f32,
    velocity: f32,
}

/// Scroll area with Android 12+ elastic stretch overscroll at top and bottom edges.
pub fn stretch_scroll_area<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    enabled: bool,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let state_id = ui.make_persistent_id(id_salt).with("m3_overscroll");
    let mut state: OverscrollState = ui
        .ctx()
        .data_mut(|d| d.get_temp::<OverscrollState>(state_id).unwrap_or_default());

    let dt = ui.input(|i| i.stable_dt).clamp(0.001, 0.05);
    let wheel_y = ui.input(|i| i.smooth_scroll_delta.y);

    // Apply elastic visual stretch (max 44px pull, subtle vertical spacing stretch up to +38%)
    let clamped_pull = if enabled {
        let sign = state.pull.signum();
        let mag = state.pull.abs();
        sign * 44.0 * (1.0 - (-mag / 90.0).exp())
    } else {
        0.0
    };
    let stretch_ratio = (clamped_pull.abs() / 44.0).clamp(0.0, 1.0);

    let mut inner_result: Option<R> = None;
    let avail_h = ui.available_height().max(80.0);
    let output = ScrollArea::vertical()
        .id_salt(state_id.with("scroll"))
        .max_height(avail_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // Subtle Android 12 stretch: expand item spacing proportionally to edge pull
            if enabled && stretch_ratio > 0.005 {
                ui.spacing_mut().item_spacing.y *= 1.0 + stretch_ratio * 0.38;
            }
            if clamped_pull > 0.5 {
                ui.add_space(clamped_pull);
            }
            inner_result = Some(add_contents(ui));
            if clamped_pull < -0.5 {
                ui.add_space(-clamped_pull);
            }
        });

    if enabled {
        let max_offset = (output.content_size.y - output.inner_rect.height()).max(0.0);
        let at_top = output.state.offset.y <= 0.5;
        let at_bottom = output.state.offset.y >= max_offset - 0.5;
        let hovered = ui.rect_contains_pointer(output.inner_rect);

        if hovered && wheel_y.abs() > 0.1 {
            if at_top && wheel_y > 0.0 {
                state.pull = (state.pull + wheel_y * 0.65).min(240.0);
                state.velocity = 0.0;
            } else if at_bottom && wheel_y < 0.0 {
                state.pull = (state.pull + wheel_y * 0.65).max(-240.0);
                state.velocity = 0.0;
            }
        }

        // Critically-damped spring return when not actively pushing past edge
        if state.pull.abs() > 0.05 || state.velocity.abs() > 0.05 {
            let stiffness = 190.0_f32;
            let damping = 2.0 * stiffness.sqrt(); // critically damped
            let accel = -stiffness * state.pull - damping * state.velocity;
            state.velocity += accel * dt;
            state.pull += state.velocity * dt;
            if state.pull.abs() < 0.15 && state.velocity.abs() < 0.5 {
                state.pull = 0.0;
                state.velocity = 0.0;
            } else {
                ui.ctx().request_repaint();
            }
        }

        // Subtle crimson M3 edge-glow indicator on the stretched edge
        if stretch_ratio > 0.04 {
            let rect = output.inner_rect;
            let alpha = (stretch_ratio * 72.0) as u8;
            let glow_color = egui::Color32::from_rgba_unmultiplied(
                M3Colors::accent_crimson().r(),
                M3Colors::accent_crimson().g(),
                M3Colors::accent_crimson().b(),
                alpha,
            );
            let h = 4.0 + stretch_ratio * 10.0;
            let bar = if clamped_pull > 0.0 {
                egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, rect.min.y + h))
            } else {
                egui::Rect::from_min_max(egui::pos2(rect.min.x, rect.max.y - h), rect.max)
            };
            ui.painter()
                .rect_filled(bar, egui::CornerRadius::same(8), glow_color);
        }
    } else {
        state = OverscrollState::default();
    }

    ui.ctx().data_mut(|d| d.insert_temp(state_id, state));
    let _ = Id::NULL;
    inner_result.unwrap()
}
