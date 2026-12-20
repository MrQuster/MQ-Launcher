//! Clean 36x20px toggle switch component.

use egui::{Color32, CornerRadius, CursorIcon, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

use crate::components::registry::{register_widget, ElementKind, ElementMeta};
use crate::theme::Tokens;

pub fn toggle_switch(ui: &mut Ui, tokens: &Tokens, on: &mut bool) -> Response {
    let style = crate::theme_styles::ThemeStyleParams::active(ui.ctx());
    if style.refraction_border {
        return liquid_glass_toggle(ui, tokens, &style, on);
    }

    let desired_size = Vec2::new(40.0, 24.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    let track_rect = egui::Rect::from_center_size(rect.center(), Vec2::new(36.0, 20.0));

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }

    let t = crate::animation::animate_spring_bool(
        ui.ctx(),
        response.id,
        *on,
        crate::animation::SpringConfig::snappy(),
    );
    let press_t = crate::animation::animate_spring_bool(
        ui.ctx(),
        response.id.with("toggle_press"),
        response.is_pointer_button_down_on(),
        crate::animation::SpringConfig::snappy().with_stiffness(560.0),
    );

    let bg_color = crate::theme::blend_color(tokens.bg_input, tokens.accent, t);
    let border_color = crate::theme::blend_color(tokens.border, tokens.accent, t);

    let painter = ui.painter();
    painter.rect(
        track_rect,
        10.0,
        bg_color,
        Stroke::new(1.0_f32, border_color),
        egui::StrokeKind::Inside,
    );

    let circle_x = egui::lerp((track_rect.left() + 10.0)..=(track_rect.right() - 10.0), t);
    let knob_color = crate::theme_styles::lerp_rgba(tokens.text_muted, tokens.accent_text, t);
    let knob_r = 7.0 * (1.0 - 0.12 * press_t);
    painter.circle_filled(
        egui::pos2(circle_x, track_rect.center().y),
        knob_r,
        knob_color,
    );

    register_widget(
        ui,
        &response,
        ElementMeta::new(ElementKind::Toggle)
            .text(if *on { "on" } else { "off" })
            .active(*on)
            .fg(knob_color)
            .bg(bg_color),
    );

    response
}

fn liquid_glass_toggle(
    ui: &mut Ui,
    tokens: &Tokens,
    style: &crate::theme_styles::ThemeStyleParams,
    on: &mut bool,
) -> Response {
    let desired_size = Vec2::new(52.0, 28.0);
    let (track_rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click_and_drag());

    let drag_key = response.id.with("lg_toggle_drag_frac");
    let mut drag_frac = ui
        .ctx()
        .data(|d| d.get_temp::<Option<f32>>(drag_key))
        .flatten();

    if response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        if let Some(pos) = response.interact_pointer_pos() {
            let usable = (track_rect.width() - 6.0 - 30.0).max(1.0);
            let frac = ((pos.x - (track_rect.left() + 3.0 + 15.0)) / usable).clamp(0.0, 1.0);
            drag_frac = Some(frac);
            ui.ctx().data_mut(|d| d.insert_temp(drag_key, Some(frac)));
        }
    } else if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if response.drag_stopped() {
        if let Some(frac) = drag_frac.take() {
            let new_on = frac > 0.5;
            if new_on != *on {
                *on = new_on;
                response.mark_changed();
            }
        }
        ui.ctx().data_mut(|d| d.remove::<Option<f32>>(drag_key));
    } else if response.clicked() {
        *on = !*on;
        response.mark_changed();
    } else if !response.dragged() && drag_frac.is_some() {
        drag_frac = None;
        ui.ctx().data_mut(|d| d.remove::<Option<f32>>(drag_key));
    }

    let target_t = if *on { 1.0 } else { 0.0 };
    let t = if let Some(frac) = drag_frac {
        let _ = crate::animation::animate_spring_f32(
            ui.ctx(),
            response.id,
            frac,
            crate::animation::SpringConfig::liquid_glass(),
        );
        frac
    } else {
        crate::animation::animate_spring_f32(
            ui.ctx(),
            response.id,
            target_t,
            crate::animation::SpringConfig::liquid_glass(),
        )
    };
    let is_held = response.is_pointer_button_down_on() || response.dragged();
    let press_t = crate::animation::animate_spring_bool(
        ui.ctx(),
        response.id.with("toggle_press"),
        is_held,
        crate::animation::SpringConfig::liquid_glass(),
    );

    let off_color = Color32::from_rgba_unmultiplied(255, 255, 255, 56);
    let track_color = crate::theme_styles::lerp_rgba(off_color, tokens.accent, t.clamp(0.0, 1.0));

    if ui.is_rect_visible(track_rect) {
        crate::theme_styles::paint_glass_fill_pill(ui.ctx(), ui.painter(), track_rect, track_color);

        let knob_w = 30.0 + 5.0 * press_t.clamp(0.0, 1.25);
        let knob_h = 22.0;
        let knob_left = track_rect.left() + 3.0 + (track_rect.width() - 6.0 - knob_w) * t;
        let knob_rect = Rect::from_min_size(
            Pos2::new(knob_left, track_rect.top() + 3.0),
            Vec2::new(knob_w, knob_h),
        );
        let mag = 1.22 + 0.12 * press_t.clamp(0.0, 1.0);
        crate::theme_styles::paint_glass_lens(
            ui.ctx(),
            ui.painter(),
            knob_rect,
            CornerRadius::same(11),
            style,
            Color32::TRANSPARENT,
            10.0,
            11.0,
            mag,
        );
    }

    register_widget(
        ui,
        &response,
        ElementMeta::new(ElementKind::Toggle)
            .text(if *on { "on" } else { "off" })
            .active(*on)
            .fg(tokens.accent_text)
            .bg(track_color),
    );

    response
}
