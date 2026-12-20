//! Solid Button and IconButton components with 6px corner radius,
//! clear visual hover/pressed/focus states, and vector icon support.

use egui::{CursorIcon, Response, Stroke, Ui, Vec2};

use crate::components::registry::{icon_tech_name, register_widget, ElementKind, ElementMeta};
use crate::theme::{Tokens, RADIUS_BUTTON};
use crate::theme_styles::{lerp_rgba, paint_glass_surface_overlay, ThemeStyleParams};
use crate::widgets::{paint_vector_icon, VectorIcon};

fn srgb_channel_to_linear(c: u8) -> f32 {
    let s = c as f32 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn relative_luminance(c: egui::Color32) -> f32 {
    0.2126 * srgb_channel_to_linear(c.r())
        + 0.7152 * srgb_channel_to_linear(c.g())
        + 0.0722 * srgb_channel_to_linear(c.b())
}

fn wcag_contrast(a: egui::Color32, b: egui::Color32) -> f32 {
    let l1 = relative_luminance(a);
    let l2 = relative_luminance(b);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

/// Ensures button foreground text/icon meets WCAG AA (`>= 4.5:1`) against `bg`.
pub(crate) fn contrast_fg_for_bg(preferred_fg: egui::Color32, bg: egui::Color32) -> egui::Color32 {
    if wcag_contrast(preferred_fg, bg) >= 4.5 {
        return preferred_fg;
    }
    let dark_ink = egui::Color32::from_rgb(0x0B, 0x10, 0x14);
    let light_ink = egui::Color32::WHITE;
    if wcag_contrast(dark_ink, bg) >= wcag_contrast(light_ink, bg) {
        dark_ink
    } else {
        light_ink
    }
}

/// Renders a primary action button (e.g. "Играть", "Создать", "Сохранить")
/// using the single accent color (`#4C9A82` in Matte Dark) with high contrast text.
pub fn button_primary(
    ui: &mut Ui,
    tokens: &Tokens,
    icon: Option<VectorIcon>,
    text: &str,
) -> Response {
    let style = ThemeStyleParams::active(ui.ctx());
    let base_rgb = crate::theme::blend_color(tokens.bg_surface, tokens.accent, 0.26);
    let hover_rgb = crate::theme::blend_color(tokens.bg_surface, tokens.accent, 0.38);
    let active_rgb = crate::theme::blend_color(tokens.bg_surface, tokens.accent, 0.44);
    let fg_color = contrast_fg_for_bg(tokens.text, base_rgb);
    let text_w = ui
        .painter()
        .layout_no_wrap(text.to_owned(), egui::FontId::proportional(13.5), fg_color)
        .size()
        .x;
    let width = text_w + if icon.is_some() { 46.0 } else { 24.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), egui::Sense::click());

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let anim = crate::animation::animate_interaction(
        ui.ctx(),
        response.id.with("hover_anim"),
        response.hovered(),
        response.is_pointer_button_down_on(),
    );
    let hover_t = anim.hover_t;
    let visual_rect = anim.transform_rect(rect);
    let (bg_color, fg_color) = if style.refraction_border {
        let tint_rgb = crate::theme::blend_color(
            tokens.accent,
            tokens.accent_hover,
            (hover_t + 0.30 * anim.press_t).min(1.0),
        );
        let tint_alpha = (0.46 + 0.10 * hover_t + 0.08 * anim.press_t).clamp(0.42, 0.68);
        let bg_col = crate::theme_styles::with_alpha(tint_rgb, tint_alpha);
        let approx_over_dark = crate::theme::blend_color(tokens.bg_app, tint_rgb, tint_alpha);
        let fg_col = contrast_fg_for_bg(tokens.text, approx_over_dark);
        (bg_col, fg_col)
    } else {
        let bg_rgb = crate::theme::blend_color(
            base_rgb,
            hover_rgb,
            (hover_t + 0.30 * anim.press_t).min(1.0),
        );
        let bg_rgb = if anim.press_t > 0.5 {
            crate::theme::blend_color(bg_rgb, active_rgb, anim.press_t)
        } else {
            bg_rgb
        };
        let bg_alpha = style.surface_alpha.max(0.84);
        (
            crate::theme_styles::with_alpha(bg_rgb, bg_alpha),
            contrast_fg_for_bg(tokens.text, bg_rgb),
        )
    };

    let painter = ui.painter();
    let btn_radius = style.control_corner_radius(visual_rect.height(), RADIUS_BUTTON);
    if style.refraction_border {
        crate::theme_styles::paint_tinted_glass_pill(
            ui.ctx(),
            painter,
            visual_rect,
            btn_radius,
            &style,
            tokens,
            bg_color,
            hover_t,
        );
    } else {
        painter.rect_filled(visual_rect, btn_radius, bg_color);
        painter.rect_stroke(
            visual_rect,
            btn_radius,
            Stroke::new(1.5_f32, tokens.accent),
            egui::StrokeKind::Inside,
        );
        paint_glass_surface_overlay(
            ui.ctx(),
            painter,
            visual_rect,
            btn_radius,
            &style,
            tokens,
            hover_t,
            true,
        );
    }

    if response.has_focus() {
        painter.rect_stroke(
            visual_rect.expand(2.0),
            btn_radius,
            Stroke::new(2.0_f32, tokens.accent_hover),
            egui::StrokeKind::Outside,
        );
    }

    let mut content_left = visual_rect.left() + 12.0;
    if let Some(ic) = icon {
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(content_left, visual_rect.center().y - 8.0),
            Vec2::splat(16.0),
        );
        paint_vector_icon(painter, icon_rect, ic, fg_color);
        content_left += 22.0;
    }

    let text_pos = egui::pos2(content_left, visual_rect.center().y - 7.0);
    painter.text(
        text_pos,
        egui::Align2::LEFT_TOP,
        text,
        egui::FontId::proportional(13.5),
        fg_color,
    );

    if ui.is_enabled() {
        register_widget(
            ui,
            &response,
            ElementMeta::new(ElementKind::Button)
                .label(text)
                .text(text)
                .fg(fg_color)
                .bg(bg_color),
        );
    }

    response
}

/// Renders a secondary / neutral button with surface background and 1px border.
pub fn button_secondary(
    ui: &mut Ui,
    tokens: &Tokens,
    icon: Option<VectorIcon>,
    text: &str,
) -> Response {
    let text_w = ui
        .painter()
        .layout_no_wrap(
            text.to_owned(),
            egui::FontId::proportional(13.0),
            tokens.text,
        )
        .size()
        .x;
    let width = text_w + if icon.is_some() { 42.0 } else { 22.0 };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 32.0), egui::Sense::click());

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let style = ThemeStyleParams::active(ui.ctx());
    let anim = crate::animation::animate_interaction(
        ui.ctx(),
        response.id.with("hover_anim"),
        response.hovered(),
        response.is_pointer_button_down_on(),
    );
    let hover_t = anim.hover_t;
    let visual_rect = anim.transform_rect(rect);
    let idle_fill = style.surface_fill(tokens);
    let hover_fill = style.surface_hover_fill(tokens);
    let bg_color = lerp_rgba(idle_fill, hover_fill, hover_t);
    let stroke_color = lerp_rgba(
        lerp_rgba(tokens.border, tokens.border_strong, hover_t),
        tokens.accent,
        anim.press_t,
    );

    let painter = ui.painter();
    let btn_radius = style.control_corner_radius(visual_rect.height(), RADIUS_BUTTON);
    if style.refraction_border {
        paint_glass_surface_overlay(
            ui.ctx(),
            painter,
            visual_rect,
            btn_radius,
            &style,
            tokens,
            hover_t,
            true,
        );
    } else {
        painter.rect_filled(visual_rect, btn_radius, bg_color);
        painter.rect_stroke(
            visual_rect,
            btn_radius,
            Stroke::new(1.0_f32, stroke_color),
            egui::StrokeKind::Inside,
        );
        paint_glass_surface_overlay(
            ui.ctx(),
            painter,
            visual_rect,
            btn_radius,
            &style,
            tokens,
            hover_t,
            true,
        );
    }

    if response.has_focus() {
        painter.rect_stroke(
            visual_rect.expand(2.0),
            btn_radius,
            Stroke::new(2.0_f32, tokens.accent),
            egui::StrokeKind::Outside,
        );
    }

    let mut content_left = visual_rect.left() + 10.0;
    if let Some(ic) = icon {
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(content_left, visual_rect.center().y - 7.5),
            Vec2::splat(15.0),
        );
        paint_vector_icon(painter, icon_rect, ic, tokens.text);
        content_left += 20.0;
    }

    let text_pos = egui::pos2(content_left, visual_rect.center().y - 6.5);
    painter.text(
        text_pos,
        egui::Align2::LEFT_TOP,
        text,
        egui::FontId::proportional(13.0),
        tokens.text,
    );

    if ui.is_enabled() {
        register_widget(
            ui,
            &response,
            ElementMeta::new(ElementKind::Button)
                .label(text)
                .text(text)
                .fg(tokens.text)
                .bg(bg_color),
        );
    }

    response
}

/// Compact square icon button (32x32px) for toolbar actions (e.g. folder, refresh, menu).
pub fn icon_button(ui: &mut Ui, tokens: &Tokens, icon: VectorIcon, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), egui::Sense::click());

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let style = ThemeStyleParams::active(ui.ctx());
    let anim = crate::animation::animate_interaction(
        ui.ctx(),
        response.id.with("hover_anim"),
        response.hovered(),
        response.is_pointer_button_down_on(),
    );
    let hover_t = anim.hover_t;
    let visual_rect = anim.transform_rect(rect);
    let bg = lerp_rgba(
        style.surface_fill(tokens),
        style.surface_hover_fill(tokens),
        hover_t,
    );
    let border = lerp_rgba(
        lerp_rgba(tokens.border, tokens.border_strong, hover_t),
        tokens.accent,
        anim.press_t,
    );

    let painter = ui.painter();
    let btn_radius = if style.refraction_border {
        egui::CornerRadius::same(16)
    } else {
        style.control_corner_radius(visual_rect.height(), RADIUS_BUTTON)
    };
    if style.refraction_border {
        paint_glass_surface_overlay(
            ui.ctx(),
            painter,
            visual_rect,
            btn_radius,
            &style,
            tokens,
            hover_t,
            true,
        );
    } else {
        painter.rect_filled(visual_rect, btn_radius, bg);
        painter.rect_stroke(
            visual_rect,
            btn_radius,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        paint_glass_surface_overlay(
            ui.ctx(),
            painter,
            visual_rect,
            btn_radius,
            &style,
            tokens,
            hover_t,
            true,
        );
    }

    let icon_rect = visual_rect.shrink(8.0);
    let icon_col = lerp_rgba(tokens.text_muted, tokens.text, hover_t);
    paint_vector_icon(painter, icon_rect, icon, icon_col);

    register_widget(
        ui,
        &response,
        ElementMeta::new(ElementKind::IconButton)
            .tech_name(icon_tech_name(icon))
            .tooltip(tooltip)
            .fg(icon_col)
            .bg(bg),
    );

    if !tooltip.is_empty() {
        response.on_hover_text(tooltip)
    } else {
        response
    }
}
