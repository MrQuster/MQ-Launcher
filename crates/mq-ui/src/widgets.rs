//! Zero-emoji geometric vector icons (`egui::Painter`), styled Dark Glass buttons,
//! 4px version badges, status indicators, and Nearest-Neighbor 2D skin head avatar rendering.

use std::collections::HashMap;

use egui::{
    Color32, ColorImage, Context, CornerRadius, FontId, Painter, Pos2, Rect, Response, Sense,
    Shape, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};
use mq_auth::{generate_offline_geometric_avatar, SkinHeadAvatar};

use crate::components::registry::{icon_tech_name, register_widget, ElementKind, ElementMeta};
use crate::theme::{
    blend_color, Tokens, ACCENT_COBALT, ACCENT_EMERALD, BORDER_SUBTLE, BUTTON_PADDING,
    CARD_SURFACE, RADIUS_BUTTON, RADIUS_TAG, TEXT_PRIMARY,
};
use crate::theme_styles::{lerp_rgba, paint_glass_surface_overlay, ThemeStyleParams};

/// Crisp vector icons drawn procedurally via [`egui::Painter`] (strict zero-emoji policy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VectorIcon {
    Play,
    Stop,
    Check,
    Verify,
    Folder,
    Plus,
    Trash,
    Search,
    Layers,
    Catalog,
    User,
    Cpu,
    Settings,
    Refresh,
    Copy,
    ChevronRight,
    ChevronDown,
    ChevronsLeft,
    ChevronsRight,
    Activity,
    Warning,
    Shield,
    Download,
    Cross,
    Terminal,
    Globe,
    Eye,
    Edit,
    Cube,
    Server,
    Key,
    Info,
}

#[inline]
fn rel_pos(rect: Rect, nx: f32, ny: f32) -> Pos2 {
    Pos2::new(
        (rect.left() + rect.width() * nx).round(),
        (rect.top() + rect.height() * ny).round(),
    )
}

#[inline]
fn lucide_pos(rect: Rect, x: f32, y: f32) -> Pos2 {
    Pos2::new(
        rect.left() + rect.width() * (x / 24.0),
        rect.top() + rect.height() * (y / 24.0),
    )
}

/// Paints a geometric [`VectorIcon::ChevronDown`] that smoothly morphs toward pointing up as `open_t` goes `0.0 -> 1.0`.
pub fn paint_animated_chevron(painter: &Painter, rect: Rect, open_t: f32, color: Color32) {
    let t = open_t.clamp(0.0, 1.0);
    let base_size = rect.width().min(rect.height());
    let stroke_w = crate::state::safe_clamp_f32(base_size * (1.5 / 16.0), 1.25, 2.25);
    let y_outer = 9.0 + 6.0 * t;
    let y_mid = 15.0 - 6.0 * t;
    painter.add(Shape::line(
        vec![
            lucide_pos(rect, 6.0, y_outer),
            lucide_pos(rect, 12.0, y_mid),
            lucide_pos(rect, 18.0, y_outer),
        ],
        Stroke::new(stroke_w, color),
    ));
}

/// Paints a geometric [`VectorIcon`] inside `rect` using `color` without any emoji glyphs.
pub fn paint_vector_icon(painter: &Painter, rect: Rect, icon: VectorIcon, color: Color32) {
    let r = rect.shrink((rect.width().min(rect.height()) * 0.10).max(1.0));
    let base_size = rect.width().min(rect.height());
    // Lucide-calibrated 1.5px stroke at 16px icon size.
    let stroke_w = crate::state::safe_clamp_f32(base_size * (1.5 / 16.0), 1.25, 2.25);
    let stroke = Stroke::new(stroke_w, color);

    match icon {
        VectorIcon::Play => {
            let pts = vec![
                rel_pos(r, 0.22, 0.14),
                rel_pos(r, 0.86, 0.50),
                rel_pos(r, 0.22, 0.86),
            ];
            painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        VectorIcon::Stop => {
            let sq = Rect::from_min_max(rel_pos(r, 0.20, 0.20), rel_pos(r, 0.80, 0.80));
            painter.rect_filled(sq, CornerRadius::same(2), color);
        }
        VectorIcon::Check => {
            let p1 = rel_pos(r, 0.16, 0.54);
            let p2 = rel_pos(r, 0.42, 0.78);
            let p3 = rel_pos(r, 0.86, 0.24);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p2, p3], stroke);
        }
        VectorIcon::Verify => {
            let center = r.center();
            let rad = r.width().min(r.height()) * 0.44;
            painter.circle_stroke(center, rad, stroke);
            let p1 = rel_pos(r, 0.28, 0.52);
            let p2 = rel_pos(r, 0.45, 0.68);
            let p3 = rel_pos(r, 0.74, 0.34);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p2, p3], stroke);
        }
        VectorIcon::Folder => {
            let tab_pts = vec![
                rel_pos(r, 0.10, 0.28),
                rel_pos(r, 0.42, 0.28),
                rel_pos(r, 0.52, 0.40),
                rel_pos(r, 0.10, 0.40),
            ];
            painter.add(Shape::convex_polygon(tab_pts, Color32::TRANSPARENT, stroke));
            let body = Rect::from_min_max(rel_pos(r, 0.10, 0.38), rel_pos(r, 0.90, 0.84));
            painter.rect_stroke(body, CornerRadius::same(2), stroke, StrokeKind::Inside);
        }
        VectorIcon::Plus => {
            painter.line_segment([rel_pos(r, 0.50, 0.16), rel_pos(r, 0.50, 0.84)], stroke);
            painter.line_segment([rel_pos(r, 0.16, 0.50), rel_pos(r, 0.84, 0.50)], stroke);
        }
        VectorIcon::Trash => {
            painter.line_segment([rel_pos(r, 0.18, 0.26), rel_pos(r, 0.82, 0.26)], stroke);
            painter.line_segment([rel_pos(r, 0.38, 0.16), rel_pos(r, 0.62, 0.16)], stroke);
            let can = Rect::from_min_max(rel_pos(r, 0.26, 0.28), rel_pos(r, 0.74, 0.86));
            painter.rect_stroke(can, CornerRadius::same(2), stroke, StrokeKind::Inside);
            painter.line_segment([rel_pos(r, 0.42, 0.42), rel_pos(r, 0.42, 0.72)], stroke);
            painter.line_segment([rel_pos(r, 0.58, 0.42), rel_pos(r, 0.58, 0.72)], stroke);
        }
        VectorIcon::Search => {
            let lens_center = rel_pos(r, 0.42, 0.42);
            let lens_rad = r.width().min(r.height()) * 0.28;
            painter.circle_stroke(lens_center, lens_rad, stroke);
            painter.line_segment([rel_pos(r, 0.62, 0.62), rel_pos(r, 0.88, 0.88)], stroke);
        }
        VectorIcon::Layers => {
            let top_diamond = vec![
                lucide_pos(rect, 12.0, 2.0),
                lucide_pos(rect, 22.0, 7.0),
                lucide_pos(rect, 12.0, 12.0),
                lucide_pos(rect, 2.0, 7.0),
            ];
            painter.add(Shape::closed_line(top_diamond, stroke));
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 2.0, 12.0),
                    lucide_pos(rect, 12.0, 17.0),
                    lucide_pos(rect, 22.0, 12.0),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 2.0, 17.0),
                    lucide_pos(rect, 12.0, 22.0),
                    lucide_pos(rect, 22.0, 17.0),
                ],
                stroke,
            ));
        }
        VectorIcon::Catalog => {
            for (x0, y0) in [(3.0, 3.0), (14.0, 3.0), (3.0, 14.0), (14.0, 14.0)] {
                let cell = Rect::from_min_max(
                    lucide_pos(rect, x0, y0),
                    lucide_pos(rect, x0 + 7.0, y0 + 7.0),
                );
                painter.rect_stroke(cell, CornerRadius::same(1), stroke, StrokeKind::Inside);
            }
        }
        VectorIcon::User => {
            let head_c = lucide_pos(rect, 12.0, 7.0);
            let head_r = base_size * (4.0 / 24.0);
            painter.circle_stroke(head_c, head_r, stroke);
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 5.0, 21.0),
                    lucide_pos(rect, 5.0, 19.0),
                    lucide_pos(rect, 7.0, 16.0),
                    lucide_pos(rect, 17.0, 16.0),
                    lucide_pos(rect, 19.0, 19.0),
                    lucide_pos(rect, 19.0, 21.0),
                ],
                stroke,
            ));
        }
        VectorIcon::Cpu => {
            let body = Rect::from_min_max(rel_pos(r, 0.24, 0.24), rel_pos(r, 0.76, 0.76));
            painter.rect_stroke(body, CornerRadius::same(2), stroke, StrokeKind::Inside);
            let die = Rect::from_min_max(rel_pos(r, 0.38, 0.38), rel_pos(r, 0.62, 0.62));
            painter.rect_filled(die, CornerRadius::same(1), color);
            for t in [0.36_f32, 0.64_f32] {
                painter.line_segment([rel_pos(r, t, 0.08), rel_pos(r, t, 0.24)], stroke);
                painter.line_segment([rel_pos(r, t, 0.76), rel_pos(r, t, 0.92)], stroke);
                painter.line_segment([rel_pos(r, 0.08, t), rel_pos(r, 0.24, t)], stroke);
                painter.line_segment([rel_pos(r, 0.76, t), rel_pos(r, 0.92, t)], stroke);
            }
        }
        VectorIcon::Settings => {
            let knob_r = base_size * (2.0 / 24.0);
            for (y, kx) in [
                (5.0_f32, 12.0_f32),
                (12.0_f32, 8.0_f32),
                (19.0_f32, 16.0_f32),
            ] {
                painter.line_segment(
                    [lucide_pos(rect, 3.0, y), lucide_pos(rect, kx - 2.0, y)],
                    stroke,
                );
                painter.circle_stroke(lucide_pos(rect, kx, y), knob_r, stroke);
                painter.line_segment(
                    [lucide_pos(rect, kx + 2.0, y), lucide_pos(rect, 21.0, y)],
                    stroke,
                );
            }
        }
        VectorIcon::Refresh => {
            let center = r.center();
            let rad = r.width().min(r.height()) * 0.34;
            painter.circle_stroke(center, rad, stroke);
            let arrow = vec![
                rel_pos(r, 0.68, 0.14),
                rel_pos(r, 0.88, 0.22),
                rel_pos(r, 0.74, 0.38),
            ];
            painter.add(Shape::convex_polygon(arrow, color, Stroke::NONE));
        }
        VectorIcon::Copy => {
            let back = Rect::from_min_max(rel_pos(r, 0.16, 0.16), rel_pos(r, 0.66, 0.66));
            let front = Rect::from_min_max(rel_pos(r, 0.34, 0.34), rel_pos(r, 0.84, 0.84));
            painter.rect_stroke(back, CornerRadius::same(2), stroke, StrokeKind::Inside);
            painter.rect_filled(front, CornerRadius::same(2), CARD_SURFACE);
            painter.rect_stroke(front, CornerRadius::same(2), stroke, StrokeKind::Inside);
        }
        VectorIcon::ChevronRight => {
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 9.0, 6.0),
                    lucide_pos(rect, 15.0, 12.0),
                    lucide_pos(rect, 9.0, 18.0),
                ],
                stroke,
            ));
        }
        VectorIcon::ChevronDown => {
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 6.0, 9.0),
                    lucide_pos(rect, 12.0, 15.0),
                    lucide_pos(rect, 18.0, 9.0),
                ],
                stroke,
            ));
        }
        VectorIcon::ChevronsLeft => {
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 11.0, 17.0),
                    lucide_pos(rect, 6.0, 12.0),
                    lucide_pos(rect, 11.0, 7.0),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 18.0, 17.0),
                    lucide_pos(rect, 13.0, 12.0),
                    lucide_pos(rect, 18.0, 7.0),
                ],
                stroke,
            ));
        }
        VectorIcon::ChevronsRight => {
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 6.0, 17.0),
                    lucide_pos(rect, 11.0, 12.0),
                    lucide_pos(rect, 6.0, 7.0),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 13.0, 17.0),
                    lucide_pos(rect, 18.0, 12.0),
                    lucide_pos(rect, 13.0, 7.0),
                ],
                stroke,
            ));
        }
        VectorIcon::Activity => {
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 2.0, 12.0),
                    lucide_pos(rect, 6.0, 12.0),
                    lucide_pos(rect, 9.0, 3.0),
                    lucide_pos(rect, 15.0, 21.0),
                    lucide_pos(rect, 18.0, 12.0),
                    lucide_pos(rect, 22.0, 12.0),
                ],
                stroke,
            ));
        }
        VectorIcon::Warning => {
            let tri = vec![
                rel_pos(r, 0.50, 0.14),
                rel_pos(r, 0.88, 0.84),
                rel_pos(r, 0.12, 0.84),
            ];
            painter.add(Shape::closed_line(tri, stroke));
            painter.line_segment([rel_pos(r, 0.50, 0.38), rel_pos(r, 0.50, 0.62)], stroke);
            painter.circle_filled(rel_pos(r, 0.50, 0.73), stroke_w * 0.7, color);
        }
        VectorIcon::Shield => {
            let shield = vec![
                rel_pos(r, 0.50, 0.12),
                rel_pos(r, 0.84, 0.26),
                rel_pos(r, 0.78, 0.62),
                rel_pos(r, 0.50, 0.88),
                rel_pos(r, 0.22, 0.62),
                rel_pos(r, 0.16, 0.26),
            ];
            painter.add(Shape::closed_line(shield, stroke));
            painter.line_segment([rel_pos(r, 0.36, 0.52), rel_pos(r, 0.47, 0.64)], stroke);
            painter.line_segment([rel_pos(r, 0.47, 0.64), rel_pos(r, 0.66, 0.40)], stroke);
        }
        VectorIcon::Download => {
            painter.line_segment(
                [lucide_pos(rect, 12.0, 3.0), lucide_pos(rect, 12.0, 15.0)],
                stroke,
            );
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 7.0, 10.0),
                    lucide_pos(rect, 12.0, 15.0),
                    lucide_pos(rect, 17.0, 10.0),
                ],
                stroke,
            ));
            painter.add(Shape::line(
                vec![
                    lucide_pos(rect, 3.0, 15.0),
                    lucide_pos(rect, 3.0, 19.0),
                    lucide_pos(rect, 21.0, 19.0),
                    lucide_pos(rect, 21.0, 15.0),
                ],
                stroke,
            ));
        }
        VectorIcon::Cross => {
            let p1 = rel_pos(r, 0.24, 0.24);
            let p2 = rel_pos(r, 0.76, 0.76);
            let p3 = rel_pos(r, 0.76, 0.24);
            let p4 = rel_pos(r, 0.24, 0.76);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p3, p4], stroke);
        }
        VectorIcon::Terminal => {
            let prompt1 = rel_pos(r, 0.20, 0.30);
            let prompt2 = rel_pos(r, 0.46, 0.50);
            let prompt3 = rel_pos(r, 0.20, 0.70);
            painter.line_segment([prompt1, prompt2], stroke);
            painter.line_segment([prompt2, prompt3], stroke);
            let cursor1 = rel_pos(r, 0.56, 0.70);
            let cursor2 = rel_pos(r, 0.82, 0.70);
            painter.line_segment([cursor1, cursor2], stroke);
        }
        VectorIcon::Globe => {
            let center = r.center();
            let rad = r.width().min(r.height()) * 0.40;
            painter.circle_stroke(center, rad, stroke);
            painter.line_segment([rel_pos(r, 0.10, 0.50), rel_pos(r, 0.90, 0.50)], stroke);
            painter.line_segment([rel_pos(r, 0.50, 0.10), rel_pos(r, 0.50, 0.90)], stroke);
            let mut left_arc = Vec::new();
            let mut right_arc = Vec::new();
            for i in 0..=8 {
                let t = i as f32 / 8.0;
                let y = 0.10 + 0.80 * t;
                let offset = (1.0 - (2.0 * t - 1.0).powi(2)).max(0.0).sqrt() * 0.22;
                left_arc.push(rel_pos(r, 0.50 - offset, y));
                right_arc.push(rel_pos(r, 0.50 + offset, y));
            }
            painter.add(Shape::line(left_arc, stroke));
            painter.add(Shape::line(right_arc, stroke));
        }
        VectorIcon::Eye => {
            let left = rel_pos(r, 0.15, 0.50);
            let right = rel_pos(r, 0.85, 0.50);
            let top = rel_pos(r, 0.50, 0.22);
            let bottom = rel_pos(r, 0.50, 0.78);
            painter.add(Shape::closed_line(vec![left, top, right, bottom], stroke));
            painter.circle_stroke(r.center(), r.width().min(r.height()) * 0.15, stroke);
        }
        VectorIcon::Edit => {
            let p1 = rel_pos(r, 0.22, 0.78);
            let p2 = rel_pos(r, 0.22, 0.62);
            let p3 = rel_pos(r, 0.65, 0.18);
            let p4 = rel_pos(r, 0.82, 0.35);
            let p5 = rel_pos(r, 0.38, 0.78);
            painter.add(Shape::closed_line(vec![p1, p2, p3, p4, p5], stroke));
            painter.line_segment([rel_pos(r, 0.55, 0.28), rel_pos(r, 0.72, 0.45)], stroke);
        }
        VectorIcon::Cube => {
            let top_v = rel_pos(r, 0.50, 0.12);
            let tr_v = rel_pos(r, 0.85, 0.32);
            let br_v = rel_pos(r, 0.85, 0.68);
            let bot_v = rel_pos(r, 0.50, 0.88);
            let bl_v = rel_pos(r, 0.15, 0.68);
            let tl_v = rel_pos(r, 0.15, 0.32);
            let center = rel_pos(r, 0.50, 0.50);
            painter.add(Shape::closed_line(
                vec![top_v, tr_v, br_v, bot_v, bl_v, tl_v],
                stroke,
            ));
            painter.line_segment([center, top_v], stroke);
            painter.line_segment([center, br_v], stroke);
            painter.line_segment([center, bl_v], stroke);
        }
        VectorIcon::Server => {
            let b1 = Rect::from_min_max(rel_pos(r, 0.15, 0.15), rel_pos(r, 0.85, 0.35));
            let b2 = Rect::from_min_max(rel_pos(r, 0.15, 0.40), rel_pos(r, 0.85, 0.60));
            let b3 = Rect::from_min_max(rel_pos(r, 0.15, 0.65), rel_pos(r, 0.85, 0.85));
            painter.rect_stroke(b1, CornerRadius::same(2), stroke, StrokeKind::Inside);
            painter.rect_stroke(b2, CornerRadius::same(2), stroke, StrokeKind::Inside);
            painter.rect_stroke(b3, CornerRadius::same(2), stroke, StrokeKind::Inside);
            painter.circle_filled(rel_pos(r, 0.28, 0.25), 1.5, color);
            painter.circle_filled(rel_pos(r, 0.28, 0.50), 1.5, color);
            painter.circle_filled(rel_pos(r, 0.28, 0.75), 1.5, color);
        }
        VectorIcon::Key => {
            let center = rel_pos(r, 0.35, 0.45);
            let rad = r.width().min(r.height()) * 0.22;
            painter.circle_stroke(center, rad, stroke);
            let stem_start = rel_pos(r, 0.55, 0.45);
            let stem_end = rel_pos(r, 0.85, 0.45);
            painter.line_segment([stem_start, stem_end], stroke);
            painter.line_segment([rel_pos(r, 0.72, 0.45), rel_pos(r, 0.72, 0.68)], stroke);
            painter.line_segment([rel_pos(r, 0.85, 0.45), rel_pos(r, 0.85, 0.62)], stroke);
        }
        VectorIcon::Info => {
            let center = r.center();
            let rad = r.width().min(r.height()) * 0.42;
            painter.circle_stroke(center, rad, stroke);
            painter.circle_filled(rel_pos(r, 0.50, 0.32), 1.5, color);
            painter.line_segment([rel_pos(r, 0.50, 0.46), rel_pos(r, 0.50, 0.72)], stroke);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_styled_button(
    ui: &mut Ui,
    icon: Option<VectorIcon>,
    label: &str,
    bg_idle: Color32,
    bg_hover: Color32,
    border_idle: Color32,
    border_hover: Color32,
    fg_color: Color32,
) -> Response {
    let font_id = FontId::proportional(14.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id, fg_color);
    let icon_side = if icon.is_some() { 15.0 } else { 0.0 };
    let icon_gap = if icon.is_some() && !label.is_empty() {
        8.0
    } else {
        0.0
    };

    let desired_width = BUTTON_PADDING.x * 2.0 + icon_side + icon_gap + galley.size().x;
    let desired_height = (BUTTON_PADDING.y * 2.0 + galley.size().y).max(32.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(desired_width, desired_height), Sense::click());

    if ui.is_rect_visible(rect) {
        let style = ThemeStyleParams::active(ui.ctx());
        let tokens = Tokens::active(ui.ctx());
        let hovered = response.hovered() && ui.is_enabled();
        let active = response.is_pointer_button_down_on() && ui.is_enabled();
        let anim = crate::animation::animate_interaction(
            ui.ctx(),
            response.id.with("hover_anim"),
            hovered,
            active,
        );
        let hover_t = anim.hover_t;
        let visual_rect = anim.transform_rect(rect);
        let fill = if style.refraction_border {
            lerp_rgba(bg_idle, bg_hover, (hover_t + 0.25 * anim.press_t).min(1.0))
        } else {
            let fill = blend_color(bg_idle, bg_hover, (hover_t + 0.25 * anim.press_t).min(1.0));
            Color32::from_rgba_unmultiplied(
                fill.r(),
                fill.g(),
                fill.b(),
                bg_idle.a().max(bg_hover.a()),
            )
        };
        let stroke_col = lerp_rgba(
            border_idle,
            border_hover,
            (hover_t + 0.35 * anim.press_t).min(1.0),
        );

        let painter = ui.painter();
        let btn_radius = style.control_corner_radius(visual_rect.height(), RADIUS_BUTTON);
        if style.refraction_border {
            crate::theme_styles::paint_tinted_glass_pill(
                ui.ctx(),
                painter,
                visual_rect,
                btn_radius,
                &style,
                &tokens,
                fill,
                hover_t,
            );
        } else {
            painter.rect_filled(visual_rect, btn_radius, fill);
            painter.rect_stroke(
                visual_rect,
                btn_radius,
                Stroke::new(1.0_f32, stroke_col),
                StrokeKind::Inside,
            );
            paint_glass_surface_overlay(
                ui.ctx(),
                painter,
                visual_rect,
                btn_radius,
                &style,
                &tokens,
                hover_t,
                true,
            );
        }

        let content_w = icon_side + icon_gap + galley.size().x;
        let mut cursor_x = visual_rect.center().x - content_w * 0.5;
        if let Some(ic) = icon {
            let icon_rect = Rect::from_center_size(
                Pos2::new(cursor_x + icon_side * 0.5, visual_rect.center().y),
                Vec2::splat(icon_side),
            );
            paint_vector_icon(painter, icon_rect, ic, fg_color);
            cursor_x += icon_side + icon_gap;
        }

        let text_pos = Pos2::new(cursor_x, visual_rect.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, fg_color);
    }

    let mut meta = ElementMeta::new(if label.is_empty() && icon.is_some() {
        ElementKind::IconButton
    } else {
        ElementKind::Button
    })
    .label(label)
    .text(label)
    .fg(fg_color)
    .bg(bg_idle);
    if let Some(ic) = icon {
        meta = meta.tech_name(icon_tech_name(ic));
    }
    register_widget(ui, &response, meta);

    response
}

/// Primary accent action button (tinted surface with `tokens.accent` border, `6px` rounding).
pub fn primary_emerald_button(ui: &mut Ui, icon: Option<VectorIcon>, label: &str) -> Response {
    let tokens = Tokens::active(ui.ctx());
    let style = ThemeStyleParams::active(ui.ctx());
    let (bg, bg_hover, fg_color) = if style.refraction_border {
        let bg = crate::theme_styles::with_alpha(tokens.accent, 0.46);
        let bg_hover = crate::theme_styles::with_alpha(tokens.accent_hover, 0.56);
        let approx_over_dark = blend_color(tokens.bg_app, tokens.accent, 0.46);
        let fg = crate::components::button::contrast_fg_for_bg(tokens.text, approx_over_dark);
        (bg, bg_hover, fg)
    } else {
        let bg = style.primary_button_fill(&tokens, 0.0);
        let bg_hover = style.primary_button_fill(&tokens, 1.0);
        let contrast_ref = blend_color(tokens.bg_surface, tokens.accent, 0.22);
        let fg = crate::components::button::contrast_fg_for_bg(tokens.text, contrast_ref);
        (bg, bg_hover, fg)
    };
    render_styled_button(
        ui,
        icon,
        label,
        bg,
        bg_hover,
        tokens.accent.gamma_multiply(0.85),
        tokens.accent,
        fg_color,
    )
}

/// Secondary surface button matching active theme tokens (`6px` rounding).
pub fn secondary_glass_button(ui: &mut Ui, icon: Option<VectorIcon>, label: &str) -> Response {
    let tokens = Tokens::active(ui.ctx());
    let style = ThemeStyleParams::active(ui.ctx());
    render_styled_button(
        ui,
        icon,
        label,
        style.surface_fill(&tokens),
        style.surface_hover_fill(&tokens),
        tokens.border,
        tokens.border_strong,
        tokens.text,
    )
}

/// Danger / destructive action button (`tokens.danger` border/accent, `6px` rounding).
pub fn danger_button(ui: &mut Ui, icon: Option<VectorIcon>, label: &str) -> Response {
    let tokens = Tokens::active(ui.ctx());
    let style = ThemeStyleParams::active(ui.ctx());
    let fg = crate::components::button::contrast_fg_for_bg(tokens.danger, tokens.bg_surface);
    let hover_rgb = blend_color(tokens.bg_surface, tokens.danger, 0.20);
    render_styled_button(
        ui,
        icon,
        label,
        style.surface_fill(&tokens),
        crate::theme_styles::with_alpha(hover_rgb, style.surface_alpha.max(0.82)),
        tokens.danger.gamma_multiply(0.65),
        tokens.danger,
        fg,
    )
}

/// Dynamic theme accent button with smooth hover animation via `ctx.animate_bool_with_time`.
pub fn accent_button(
    ui: &mut Ui,
    icon: Option<VectorIcon>,
    label: &str,
    accent_color: Color32,
) -> Response {
    let style = ThemeStyleParams::active(ui.ctx());
    let tokens = Tokens::active(ui.ctx());
    let fg = if style.refraction_border {
        let approx_over_dark = blend_color(tokens.bg_app, accent_color, 0.46);
        crate::components::button::contrast_fg_for_bg(tokens.text, approx_over_dark)
    } else {
        crate::components::button::contrast_fg_for_bg(Color32::WHITE, accent_color)
    };
    let font_id = FontId::proportional(13.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font_id, fg);
    let icon_w = if icon.is_some() { 16.0 + 8.0 } else { 0.0 };
    let desired_w = galley.size().x + icon_w + BUTTON_PADDING.x * 2.0;
    let desired_h = (galley.size().y + BUTTON_PADDING.y * 2.0).max(34.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(desired_w, desired_h), Sense::click());

    let hovered = response.hovered() && ui.is_enabled();
    let pressed = response.is_pointer_button_down_on() && ui.is_enabled();
    let anim = crate::animation::animate_interaction(ui.ctx(), response.id, hovered, pressed);
    let t = anim.hover_t;

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let visual_rect = anim.transform_rect(rect);
        let btn_radius = style.control_corner_radius(visual_rect.height(), RADIUS_BUTTON);
        let bg_fill = blend_color(accent_color, fg, 0.12 * t);
        let border_stroke = Stroke::new(1.0_f32, blend_color(accent_color, fg, 0.25 + 0.2 * t));
        if style.refraction_border {
            let tint_rgb = blend_color(accent_color, Color32::WHITE, 0.10 * t);
            let tint_alpha = (0.46 + 0.10 * t + 0.08 * anim.press_t).clamp(0.42, 0.68);
            let glass_fill = crate::theme_styles::with_alpha(tint_rgb, tint_alpha);
            crate::theme_styles::paint_tinted_glass_pill(
                ui.ctx(),
                painter,
                visual_rect,
                btn_radius,
                &style,
                &tokens,
                glass_fill,
                t,
            );
        } else {
            painter.rect_filled(visual_rect, btn_radius, bg_fill);
            painter.rect_stroke(visual_rect, btn_radius, border_stroke, StrokeKind::Inside);
            paint_glass_surface_overlay(
                ui.ctx(),
                painter,
                visual_rect,
                btn_radius,
                &style,
                &tokens,
                t,
                true,
            );
        }

        let content_w = galley.size().x + icon_w;
        let mut cursor_x = visual_rect.left() + (visual_rect.width() - content_w) * 0.5;

        if let Some(ic) = icon {
            let icon_rect = Rect::from_center_size(
                Pos2::new(cursor_x + 8.0, visual_rect.center().y),
                Vec2::splat(16.0),
            );
            paint_vector_icon(painter, icon_rect, ic, fg);
            cursor_x += 16.0 + 8.0;
        }

        let text_pos = Pos2::new(cursor_x, visual_rect.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, fg);
    }

    let mut meta = ElementMeta::new(ElementKind::Button)
        .label(label)
        .text(label)
        .fg(fg)
        .bg(accent_color);
    if let Some(ic) = icon {
        meta = meta.tech_name(icon_tech_name(ic));
    }
    register_widget(ui, &response, meta);

    response
}

/// Animated smooth toggle switch with sliding knob.
pub fn smooth_toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let tokens = Tokens::active(ui.ctx());
    let style = ThemeStyleParams::active(ui.ctx());
    if style.refraction_border {
        return crate::components::toggle_switch(ui, &tokens, on);
    }
    let desired_size = Vec2::new(40.0, 24.0);
    let (rect, mut response) = ui.allocate_exact_size(desired_size, Sense::click());
    let pill_rect = Rect::from_center_size(rect.center(), Vec2::new(40.0, 22.0));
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

    if ui.is_rect_visible(pill_rect) {
        let style = ThemeStyleParams::active(ui.ctx());
        let painter = ui.painter();
        let bg = blend_color(tokens.bg_input, tokens.accent, t);

        painter.rect_filled(pill_rect, CornerRadius::same(11), bg);
        if style.refraction_border {
            painter.rect_stroke(
                pill_rect,
                CornerRadius::same(11),
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(245, 250, 255, 130)),
                StrokeKind::Inside,
            );
        } else {
            painter.rect_stroke(
                pill_rect,
                CornerRadius::same(11),
                Stroke::new(1.0_f32, tokens.border_strong),
                StrokeKind::Inside,
            );
        }

        let knob_x = pill_rect.left() + 11.0 + t * (pill_rect.width() - 22.0);
        let knob_center = Pos2::new(knob_x, pill_rect.center().y);
        let knob_col = if *on {
            tokens.accent_text
        } else if tokens.is_light() {
            tokens.text_muted
        } else {
            Color32::from_rgb(0xE6, 0xE8, 0xEE)
        };
        let knob_r = 7.5 * (1.0 - 0.12 * press_t);
        painter.circle_filled(knob_center, knob_r, knob_col);
        if style.refraction_border {
            painter.circle_stroke(
                knob_center,
                knob_r,
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 195)),
            );
        }
    }

    let knob_col = if *on {
        tokens.accent_text
    } else if tokens.is_light() {
        tokens.text_muted
    } else {
        Color32::from_rgb(0xE6, 0xE8, 0xEE)
    };
    register_widget(
        ui,
        &response,
        ElementMeta::new(ElementKind::Toggle)
            .text(if *on { "on" } else { "off" })
            .active(*on)
            .fg(knob_col)
            .bg(if *on { tokens.accent } else { tokens.bg_input }),
    );

    response
}

/// Tag pill with custom color and rounded corners.
pub fn tag_pill(ui: &mut Ui, label: &str, color: Color32) {
    version_badge(ui, label, color);
}

/// Search input field with embedded vector search icon.
pub fn search_field(ui: &mut Ui, query: &mut String, hint: &str) -> Response {
    let tokens = Tokens::active(ui.ctx());
    let resp = ui
        .horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            paint_vector_icon(ui.painter(), rect, VectorIcon::Search, ACCENT_COBALT);
            ui.add(egui::TextEdit::singleline(query).hint_text(hint))
        })
        .inner;
    register_widget(
        ui,
        &resp,
        ElementMeta::new(ElementKind::Input)
            .label(hint)
            .text(query.as_str())
            .fg(tokens.text)
            .bg(tokens.bg_input),
    );
    resp
}

/// Renders a compact `4px` rounded badge (`RADIUS_TAG`) for versions, loaders, or account kinds.
pub fn version_badge(ui: &mut Ui, text: &str, color: Color32) {
    let tokens = Tokens::active(ui.ctx());
    let text_col = if tokens.is_light() {
        blend_color(color, tokens.text, 0.35)
    } else {
        blend_color(color, tokens.text, 0.25)
    };
    let font_id = FontId::monospace(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font_id, text_col);
    let pad = Vec2::new(7.0, 3.0);
    let size = galley.size() + pad * 2.0;
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());

    if ui.is_rect_visible(rect) {
        let style = ThemeStyleParams::active(ui.ctx());
        let tag_r = if style.refraction_border {
            CornerRadius::same(10)
        } else {
            RADIUS_TAG
        };
        let painter = ui.painter();
        let bg = if tokens.is_light() {
            blend_color(tokens.bg_surface, color, 0.12)
        } else {
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 28)
        };
        let border = if tokens.is_light() {
            blend_color(tokens.border, color, 0.35)
        } else {
            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 88)
        };
        painter.rect_filled(rect, tag_r, bg);
        painter.rect_stroke(
            rect,
            tag_r,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );
        painter.galley(rect.min + pad, galley, text_col);
    }
}

/// Renders a crisp colored status circle followed by a text label.
pub fn status_dot(ui: &mut Ui, color: Color32, label: &str) {
    let tokens = Tokens::active(ui.ctx());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
        if ui.is_rect_visible(dot_rect) {
            let center = dot_rect.center();
            ui.painter()
                .circle_filled(center, 4.5, color.gamma_multiply(0.28));
            ui.painter().circle_filled(center, 3.0, color);
        }
        ui.label(egui::RichText::new(label).color(tokens.text).size(13.0));
    });
}

/// Converts an `8x8` [`SkinHeadAvatar`] into an [`egui::ColorImage`] ready for [`TextureOptions::NEAREST`].
pub fn avatar_to_color_image(avatar: &SkinHeadAvatar) -> ColorImage {
    let w = avatar.width.max(1) as usize;
    let h = avatar.height.max(1) as usize;
    let expected = w * h * 4;
    if avatar.rgba.len() == expected {
        ColorImage::from_rgba_unmultiplied([w, h], &avatar.rgba)
    } else {
        let fallback = generate_offline_geometric_avatar("offline");
        ColorImage::from_rgba_unmultiplied(
            [fallback.width as usize, fallback.height as usize],
            &fallback.rgba,
        )
    }
}

/// GPU texture cache for `8x8` skin head avatars using [`TextureOptions::NEAREST`] filtering.
#[derive(Default)]
pub struct SkinAvatarCache {
    textures: HashMap<String, TextureHandle>,
}

impl SkinAvatarCache {
    /// Creates an empty [`SkinAvatarCache`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Retrieves or uploads a pixel-sharp [`TextureOptions::NEAREST`] texture for `username`.
    pub fn get_or_upload(
        &mut self,
        ctx: &Context,
        username: &str,
        avatar: Option<&SkinHeadAvatar>,
    ) -> TextureHandle {
        if let Some(handle) = self.textures.get(username) {
            return handle.clone();
        }
        let resolved = avatar
            .cloned()
            .unwrap_or_else(|| generate_offline_geometric_avatar(username));
        let image = avatar_to_color_image(&resolved);
        let handle = ctx.load_texture(
            format!("mq_skin_head_{username}"),
            image,
            TextureOptions::NEAREST,
        );
        self.textures.insert(username.to_owned(), handle.clone());
        handle
    }

    /// Invalidates a cached avatar texture by username.
    pub fn invalidate(&mut self, username: &str) {
        self.textures.remove(username);
    }

    /// Clears all cached avatar textures.
    pub fn clear(&mut self) {
        self.textures.clear();
    }
}

/// Renders a loader badge with loader-specific color styling.
pub fn loader_badge(ui: &mut Ui, loader: mq_core::ModLoaderKind) {
    let (color, name) = match loader {
        mq_core::ModLoaderKind::Vanilla => (Color32::from_rgb(0x3B, 0x82, 0xF6), "Vanilla"),
        mq_core::ModLoaderKind::Fabric => (Color32::from_rgb(0xE2, 0xB3, 0x7E), "Fabric"),
        mq_core::ModLoaderKind::Quilt => (Color32::from_rgb(0xC0, 0x84, 0xFC), "Quilt"),
        mq_core::ModLoaderKind::Forge => (Color32::from_rgb(0xF5, 0x9E, 0x0B), "Forge"),
        mq_core::ModLoaderKind::NeoForge => (Color32::from_rgb(0xF4, 0x3F, 0x5E), "NeoForge"),
    };
    version_badge(ui, name, color);
}

/// Prominent hero action button with dynamic icon, color, and animated pulsing glow.
/// Matches the 32px action toolbar height so Play sits cleanly inline beside secondary buttons.
pub fn hero_action_button(
    ui: &mut Ui,
    icon: VectorIcon,
    label: &str,
    accent_color: Color32,
) -> Response {
    let tokens = Tokens::active(ui.ctx());
    let bg = blend_color(tokens.bg_surface, accent_color, 0.24);
    let bg_hover = blend_color(tokens.bg_surface, accent_color, 0.36);
    let fg_color = crate::components::button::contrast_fg_for_bg(tokens.text, bg);
    let font_id = FontId::proportional(14.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id, fg_color);
    let icon_side = 15.0;
    let icon_gap = 8.0;
    let desired_width =
        (BUTTON_PADDING.x * 2.2 + icon_side + icon_gap + galley.size().x).max(116.0);
    let desired_height = (BUTTON_PADDING.y * 2.0 + galley.size().y).max(32.0);
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(desired_width, desired_height), Sense::click());

    if ui.is_rect_visible(rect) {
        let style = ThemeStyleParams::active(ui.ctx());
        let hovered = response.hovered() && ui.is_enabled();
        let active = response.is_pointer_button_down_on() && ui.is_enabled();
        let anim = crate::animation::animate_interaction(
            ui.ctx(),
            response.id.with("hero_hover"),
            hovered,
            active,
        );
        let hover_t = anim.hover_t;
        let visual_rect = anim.transform_rect(rect);
        let fill = lerp_rgba(bg, bg_hover, hover_t);
        let fill = crate::theme_styles::with_alpha(fill, style.surface_alpha.max(0.72));

        let painter = ui.painter();
        let btn_radius = style.control_corner_radius(visual_rect.height(), RADIUS_BUTTON);
        let glow_expand = 1.0 + 1.5 * hover_t * (1.0 - anim.press_t);
        let glow_alpha = 0.14 + 0.22 * hover_t;
        painter.rect_filled(
            visual_rect.expand(glow_expand),
            btn_radius,
            accent_color.gamma_multiply(glow_alpha),
        );

        if style.refraction_border {
            crate::theme_styles::paint_tinted_glass_pill(
                ui.ctx(),
                painter,
                visual_rect,
                btn_radius,
                &style,
                &tokens,
                fill,
                hover_t,
            );
        } else {
            painter.rect_filled(visual_rect, btn_radius, fill);
            painter.rect_stroke(
                visual_rect,
                btn_radius,
                Stroke::new(1.5_f32, accent_color),
                StrokeKind::Inside,
            );
            paint_glass_surface_overlay(
                ui.ctx(),
                painter,
                visual_rect,
                btn_radius,
                &style,
                &tokens,
                hover_t,
                true,
            );
        }

        let mut cursor_x = visual_rect.left()
            + (visual_rect.width() - (icon_side + icon_gap + galley.size().x)) * 0.5;
        let icon_rect = Rect::from_center_size(
            Pos2::new(cursor_x + icon_side * 0.5, visual_rect.center().y),
            Vec2::splat(icon_side),
        );
        paint_vector_icon(painter, icon_rect, icon, accent_color);
        cursor_x += icon_side + icon_gap;

        let text_pos = Pos2::new(cursor_x, visual_rect.center().y - galley.size().y * 0.5);
        painter.galley(text_pos, galley, fg_color);
    }

    let meta = ElementMeta::new(ElementKind::Button)
        .label(label)
        .text(label)
        .tech_name(icon_tech_name(icon))
        .fg(fg_color)
        .bg(bg);
    register_widget(ui, &response, meta);

    response
}

/// Prominent hero action button (height 40px, bold font, subtle emerald glow).
pub fn hero_play_button(ui: &mut Ui, label: &str) -> Response {
    hero_action_button(ui, VectorIcon::Play, label, ACCENT_EMERALD)
}

/// Detailed, animated download progress card showing current phase, percentage, speed, and bytes.
#[allow(clippy::too_many_arguments)]
pub fn render_download_progress_card(
    ui: &mut Ui,
    stage_name: &str,
    progress_frac: f32,
    speed_bytes_sec: f64,
    completed_bytes: u64,
    total_bytes: u64,
    completed_items: u64,
    total_items: u64,
    mut on_cancel: impl FnMut(),
) {
    let card_frame = egui::Frame::new()
        .fill(CARD_SURFACE)
        .stroke(Stroke::new(
            1.0_f32,
            crate::theme::ACCENT_COBALT.gamma_multiply(0.75),
        ))
        .corner_radius(crate::theme::RADIUS_CARD)
        .inner_margin(egui::Margin::same(14));

    card_frame.show(ui, |ui| {
        let time = ui.input(|i| i.time);
        let pulse = ((time * 4.0).sin() * 0.5 + 0.5) as f32;

        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            paint_vector_icon(
                ui.painter(),
                icon_rect,
                VectorIcon::Download,
                crate::theme::ACCENT_COBALT,
            );

            let cancel_w = 110.0;
            let middle_w = (ui.available_width() - cancel_w - 8.0).max(80.0);

            ui.allocate_ui_with_layout(
                Vec2::new(middle_w, 38.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.horizontal(|ui| {
                        let title_w = (ui.available_width() - 20.0).max(40.0);
                        ui.add_sized(
                            [title_w, 18.0],
                            egui::Label::new(
                                egui::RichText::new("ЗАГРУЗКА И ПОДГОТОВКА ИНСТАНСА")
                                    .color(TEXT_PRIMARY)
                                    .size(13.5)
                                    .strong(),
                            )
                            .truncate(),
                        );
                        let dot_alpha = 0.5 + pulse * 0.5;
                        ui.painter().circle_filled(
                            Pos2::new(ui.cursor().min.x + 6.0, ui.cursor().center().y),
                            3.5,
                            crate::theme::ACCENT_COBALT.gamma_multiply(dot_alpha),
                        );
                    });
                    let stage_w = (ui.available_width() - 8.0).max(40.0);
                    ui.add_sized(
                        [stage_w, 16.0],
                        egui::Label::new(
                            egui::RichText::new(stage_name)
                                .color(crate::theme::ACCENT_COBALT)
                                .size(12.0),
                        )
                        .truncate(),
                    );
                },
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_glass_button(ui, Some(VectorIcon::Cross), "Отменить").clicked()
                {
                    on_cancel();
                }
            });
        });

        ui.add_space(8.0);

        // Smooth animated progress bar
        let clamped = crate::state::safe_progress_clamp(progress_frac);
        let smooth_prog = crate::animation::animate_spring_f32(
            ui.ctx(),
            ui.id().with("inst_dl_bar"),
            clamped,
            crate::animation::SpringConfig::smooth(),
        )
        .clamp(0.0, 1.0);

        let bar_h = 10.0;
        let (bar_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::hover());

        if ui.is_rect_visible(bar_rect) {
            let painter = ui.painter();
            painter.rect_filled(bar_rect, RADIUS_TAG, BORDER_SUBTLE);
            if smooth_prog > 0.001 {
                let fill_w = (bar_rect.width() * smooth_prog).max(4.0);
                let fill_rect = Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_h));
                painter.rect_filled(fill_rect, RADIUS_TAG, crate::theme::ACCENT_COBALT);
                let edge_rect = Rect::from_min_size(
                    Pos2::new(fill_rect.right() - 3.0, fill_rect.top()),
                    Vec2::new(3.0, bar_h),
                );
                painter.rect_filled(edge_rect, RADIUS_TAG, Color32::WHITE.gamma_multiply(0.7));
            }
        }

        ui.add_space(8.0);

        // 4 Telemetry status metrics
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(12.0, 4.0);

            let pct_text = format!("{:.1}%", smooth_prog * 100.0);
            version_badge(
                ui,
                &format!("Прогресс: {}", pct_text),
                crate::theme::ACCENT_COBALT,
            );

            let speed_mib = speed_bytes_sec / (1024.0 * 1024.0);
            let speed_text = if speed_mib >= 1.0 {
                format!("{:.1} МБ/с", speed_mib)
            } else {
                format!("{:.0} КБ/с", speed_bytes_sec / 1024.0)
            };
            version_badge(ui, &format!("Скорость: {}", speed_text), TEXT_PRIMARY);

            let cur_mib = completed_bytes as f64 / (1024.0 * 1024.0);
            let tot_mib = total_bytes as f64 / (1024.0 * 1024.0);
            let bytes_text = if total_bytes > 0 {
                format!("{:.1} / {:.1} МБ", cur_mib, tot_mib)
            } else {
                format!("{:.1} МБ", cur_mib)
            };
            version_badge(
                ui,
                &format!("Данные: {}", bytes_text),
                crate::theme::TEXT_MUTED,
            );

            if total_items > 0 {
                let items_text = format!("{} / {} файлов", completed_items, total_items);
                version_badge(ui, &items_text, crate::theme::TEXT_MUTED);
            }
        });
    });
}

/// Renders detailed installation progress card with 7-milestone stepper and telemetry.
#[allow(clippy::too_many_arguments)]
pub fn render_detailed_install_progress_card(
    ui: &mut Ui,
    tokens: &crate::theme::Tokens,
    current_stage: crate::install_types::InstallStage,
    progress_frac: f32,
    speed_bytes_sec: f64,
    completed_bytes: u64,
    total_bytes: u64,
    completed_items: u64,
    total_items: u64,
    eta_secs: Option<u64>,
    retry_count: u32,
    mut on_cancel: impl FnMut(),
) {
    let card_frame = egui::Frame::new()
        .fill(tokens.bg_surface)
        .stroke(Stroke::new(1.0_f32, tokens.border_strong))
        .corner_radius(crate::theme::RADIUS_CARD)
        .inner_margin(egui::Margin::same(16));

    card_frame.show(ui, |ui| {
        // 1. Header with title, active stage and cancel button
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            paint_vector_icon(ui.painter(), icon_rect, VectorIcon::Download, tokens.accent);

            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("УСТАНОВКА И ПОДГОТОВКА ИНСТАНСА")
                        .color(tokens.text)
                        .size(13.5)
                        .strong(),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "Текущий этап: {}",
                        current_stage.full_localized_name()
                    ))
                    .color(tokens.accent)
                    .size(12.0),
                );
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_glass_button(ui, Some(VectorIcon::Cross), "Отменить").clicked()
                {
                    on_cancel();
                }
            });
        });

        ui.add_space(12.0);

        // 2. 7-milestone pipeline stepper:
        // «Манифест версии → Java → Клиент → Библиотеки → Нативные библиотеки → Ассеты → Проверка»
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(4.0, 4.0);
            let cur_idx = current_stage.pipeline_index();

            for (i, stage) in crate::install_types::InstallStage::ALL_DISPLAY_STAGES
                .iter()
                .enumerate()
            {
                if i > 0 {
                    ui.label(
                        egui::RichText::new("→")
                            .color(tokens.text_disabled)
                            .size(12.0),
                    );
                }

                let stage_idx = stage.pipeline_index();
                if stage_idx < cur_idx {
                    // Completed step
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                    paint_vector_icon(ui.painter(), icon_rect, VectorIcon::Check, tokens.accent);
                    ui.label(
                        egui::RichText::new(stage.localized_name())
                            .color(tokens.accent)
                            .size(12.0)
                            .strong(),
                    );
                } else if stage_idx == cur_idx {
                    // Active step
                    let label = stage.localized_name();
                    let resp = ui.label(
                        egui::RichText::new(label)
                            .color(tokens.accent)
                            .size(12.0)
                            .strong(),
                    );
                    ui.painter().line_segment(
                        [
                            Pos2::new(resp.rect.min.x, resp.rect.max.y + 1.0),
                            Pos2::new(resp.rect.max.x, resp.rect.max.y + 1.0),
                        ],
                        Stroke::new(1.5_f32, tokens.accent),
                    );
                } else {
                    // Pending step
                    let label = stage.localized_name();
                    ui.label(
                        egui::RichText::new(label)
                            .color(tokens.text_disabled)
                            .size(12.0),
                    );
                }
            }
        });

        ui.add_space(10.0);

        // 3. Smooth animated progress bar
        let clamped = crate::state::safe_progress_clamp(progress_frac);
        let smooth_prog = crate::animation::animate_spring_f32(
            ui.ctx(),
            ui.id().with("inst_detailed_dl_bar"),
            clamped,
            crate::animation::SpringConfig::smooth(),
        )
        .clamp(0.0, 1.0);

        let bar_h = 8.0;
        let (bar_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), bar_h), Sense::hover());

        if ui.is_rect_visible(bar_rect) {
            let painter = ui.painter();
            painter.rect_filled(bar_rect, RADIUS_TAG, tokens.border);
            if smooth_prog > 0.001 {
                let fill_w = (bar_rect.width() * smooth_prog).max(4.0);
                let fill_rect = Rect::from_min_size(bar_rect.min, Vec2::new(fill_w, bar_h));
                painter.rect_filled(fill_rect, RADIUS_TAG, tokens.accent);
            }
        }

        ui.add_space(10.0);

        // 4. Telemetry status badges (progress %, files N/M, speed, data, ETA, retry counter)
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);

            // Percentage
            crate::components::render_badge(
                ui,
                tokens,
                &format!("Прогресс: {:.1}%", smooth_prog * 100.0),
                crate::components::BadgeKind::Accent,
            );

            // File counter (N / M)
            let files_text = if total_items > 0 {
                format!("Файлы: {} / {}", completed_items, total_items)
            } else {
                format!("Файлы: {}", completed_items)
            };
            crate::components::render_badge(
                ui,
                tokens,
                &files_text,
                crate::components::BadgeKind::Neutral,
            );

            // Speed
            let speed_mib = speed_bytes_sec / (1024.0 * 1024.0);
            let speed_text = if speed_mib >= 1.0 {
                format!("Скорость: {:.1} МБ/с", speed_mib)
            } else {
                format!("Скорость: {:.0} КБ/с", speed_bytes_sec / 1024.0)
            };
            crate::components::render_badge(
                ui,
                tokens,
                &speed_text,
                crate::components::BadgeKind::Neutral,
            );

            // Data bytes
            let cur_mib = completed_bytes as f64 / (1024.0 * 1024.0);
            let tot_mib = total_bytes as f64 / (1024.0 * 1024.0);
            let bytes_text = if total_bytes > 0 {
                format!("Данные: {:.1} / {:.1} МБ", cur_mib, tot_mib)
            } else {
                format!("Данные: {:.1} МБ", cur_mib)
            };
            crate::components::render_badge(
                ui,
                tokens,
                &bytes_text,
                crate::components::BadgeKind::Neutral,
            );

            // Estimated Remaining Time (ETA)
            let eta_text = if let Some(secs) = eta_secs {
                if secs < 60 {
                    format!("Осталось: ~{} с", secs)
                } else if secs < 3600 {
                    format!("Осталось: ~{} мин {} с", secs / 60, secs % 60)
                } else {
                    format!("Осталось: ~{} ч {} мин", secs / 3600, (secs % 3600) / 60)
                }
            } else {
                "Осталось: расчет...".to_string()
            };
            crate::components::render_badge(
                ui,
                tokens,
                &eta_text,
                crate::components::BadgeKind::Neutral,
            );

            // Retries counter
            let retry_text = format!("Повторов: {}", retry_count);
            let retry_kind = if retry_count > 0 {
                crate::components::BadgeKind::Warning
            } else {
                crate::components::BadgeKind::Neutral
            };
            crate::components::render_badge(ui, tokens, &retry_text, retry_kind);
        });
    });
}

/// Actions that can be triggered by the user on the installation error card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallErrorCardAction {
    Retry,
    Verify,
    CopyDetails,
    OpenLog,
    Dismiss,
}

/// Renders detailed interactive installation error card with clear Russian diagnostic copy and actions.
pub fn render_detailed_install_error_card(
    ui: &mut Ui,
    tokens: &crate::theme::Tokens,
    err: &crate::install_types::InstallError,
) -> Option<InstallErrorCardAction> {
    let mut triggered_action = None;
    let frame = egui::Frame::new()
        .fill(tokens.bg_surface)
        .stroke(Stroke::new(1.0_f32, tokens.danger))
        .corner_radius(crate::theme::RADIUS_CARD)
        .inner_margin(egui::Margin::same(16));

    frame.show(ui, |ui| {
        // 1. Header with Warning icon, title, stage badge, and dismiss button
        ui.horizontal(|ui| {
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
            paint_vector_icon(ui.painter(), icon_rect, VectorIcon::Warning, tokens.danger);
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Сбой установки")
                    .size(15.0)
                    .strong()
                    .color(tokens.text),
            );
            ui.add_space(8.0);
            crate::components::render_badge(
                ui,
                tokens,
                &format!("Этап: {}", err.stage.full_localized_name()),
                crate::components::BadgeKind::Neutral,
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if secondary_glass_button(ui, Some(VectorIcon::Cross), "Закрыть").clicked() {
                    triggered_action = Some(InstallErrorCardAction::Dismiss);
                }
            });
        });

        ui.add_space(10.0);

        // 2. Friendly Russian explanation
        ui.label(
            egui::RichText::new(&err.localized_title)
                .size(14.0)
                .strong()
                .color(tokens.danger),
        );
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(&err.localized_details)
                .size(13.0)
                .color(tokens.text),
        );

        // 3. Metadata details (HTTP code, target URL, file path)
        if err.http_status.is_some() || err.target_url.is_some() || err.file_path.is_some() {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                if let Some(status) = err.http_status {
                    crate::components::render_badge(
                        ui,
                        tokens,
                        &format!("HTTP {}", status),
                        crate::components::BadgeKind::Warning,
                    );
                }
                if let Some(ref url) = err.target_url {
                    ui.label(
                        egui::RichText::new(format!("Адрес: {url}"))
                            .size(11.5)
                            .color(tokens.text_muted),
                    );
                }
                if let Some(ref path) = err.file_path {
                    ui.label(
                        egui::RichText::new(format!("Файл: {path}"))
                            .size(11.5)
                            .color(tokens.text_muted),
                    );
                }
            });
        }

        // 4. Technical cause box
        ui.add_space(10.0);
        let cause_frame = egui::Frame::new()
            .fill(tokens.bg_input)
            .stroke(Stroke::new(1.0_f32, tokens.border))
            .corner_radius(crate::theme::RADIUS_TAG)
            .inner_margin(egui::Margin::same(8));

        cause_frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(&err.raw_cause)
                    .font(FontId::monospace(11.5))
                    .color(tokens.text_muted),
            );
        });

        // 5. Interactive action buttons:
        // «Повторить» — «Проверить файлы» — «Скопировать подробности» — «Открыть лог»
        ui.add_space(14.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);

            if crate::components::button_primary(ui, tokens, Some(VectorIcon::Refresh), "Повторить")
                .on_hover_text("Повторить процесс установки инстанса")
                .clicked()
            {
                triggered_action = Some(InstallErrorCardAction::Retry);
            }

            if crate::components::button_secondary(
                ui,
                tokens,
                Some(VectorIcon::Verify),
                "Проверить файлы",
            )
            .on_hover_text("Проверить целостность и докачать недостающие или повреждённые файлы")
            .clicked()
            {
                triggered_action = Some(InstallErrorCardAction::Verify);
            }

            if crate::components::button_secondary(
                ui,
                tokens,
                Some(VectorIcon::Copy),
                "Скопировать подробности",
            )
            .on_hover_text("Скопировать детальный отчёт об ошибке без секретов в буфер обмена")
            .clicked()
            {
                triggered_action = Some(InstallErrorCardAction::CopyDetails);
            }

            if crate::components::button_secondary(
                ui,
                tokens,
                Some(VectorIcon::Folder),
                "Открыть лог",
            )
            .on_hover_text("Открыть каталог инстанса или лог-файлы")
            .clicked()
            {
                triggered_action = Some(InstallErrorCardAction::OpenLog);
            }
        });
    });

    triggered_action
}

/// Clean status pill badge with glowing dot and label.
pub fn status_pill(ui: &mut Ui, label: &str, color: Color32) {
    let font_id = FontId::proportional(11.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font_id, color);
    let dot_size = 6.0;
    let pad = Vec2::new(8.0, 3.5);
    let size = Vec2::new(
        pad.x * 2.0 + dot_size + 6.0 + galley.size().x,
        (galley.size().y + pad.y * 2.0).max(18.0),
    );
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());

    if ui.is_rect_visible(rect) {
        let style = ThemeStyleParams::active(ui.ctx());
        let tag_r = if style.refraction_border {
            CornerRadius::same(10)
        } else {
            RADIUS_TAG
        };
        let painter = ui.painter();
        let bg = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 26);
        let border = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 90);
        painter.rect_filled(rect, tag_r, bg);
        painter.rect_stroke(
            rect,
            tag_r,
            Stroke::new(1.0_f32, border),
            StrokeKind::Inside,
        );

        let dot_center = Pos2::new(rect.left() + pad.x + dot_size * 0.5, rect.center().y);
        painter.circle_filled(dot_center, dot_size * 0.5 + 1.0, color.gamma_multiply(0.35));
        painter.circle_filled(dot_center, dot_size * 0.5, color);

        let text_pos = Pos2::new(
            rect.left() + pad.x + dot_size + 6.0,
            rect.center().y - galley.size().y * 0.5,
        );
        painter.galley(text_pos, galley, color);
    }
}

/// Paints an `8x8` [`SkinHeadAvatar`] with exact Nearest-Neighbor pixel bounds inside `rect`.
pub fn paint_skin_head_in_rect(painter: &Painter, rect: Rect, avatar: &SkinHeadAvatar) {
    let cols = avatar.width.max(1) as usize;
    let rows = avatar.height.max(1) as usize;
    let expected = cols * rows * 4;
    if avatar.rgba.len() < expected {
        return;
    }

    let cell_w = rect.width() / cols as f32;
    let cell_h = rect.height() / rows as f32;

    for row in 0..rows {
        let y0 = (rect.top() + row as f32 * cell_h).floor();
        let y1 = (rect.top() + (row + 1) as f32 * cell_h)
            .floor()
            .max(y0 + 1.0);
        for col in 0..cols {
            let idx = (row * cols + col) * 4;
            let r = avatar.rgba[idx];
            let g = avatar.rgba[idx + 1];
            let b = avatar.rgba[idx + 2];
            let a = avatar.rgba[idx + 3];
            let color = Color32::from_rgba_unmultiplied(r, g, b, a);

            let x0 = (rect.left() + col as f32 * cell_w).floor();
            let x1 = (rect.left() + (col + 1) as f32 * cell_w)
                .floor()
                .max(x0 + 1.0);
            let px_rect = Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1));
            painter.rect_filled(px_rect, CornerRadius::ZERO, color);
        }
    }

    painter.rect_stroke(
        rect,
        CornerRadius::same(2),
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        StrokeKind::Inside,
    );
}

/// Allocates a `size x size` square and renders the `8x8` skin head avatar (or deterministic
/// offline geometric avatar for `username` when `avatar` is `None`) with Nearest-Neighbor crispness.
pub fn paint_skin_head_avatar(
    ui: &mut Ui,
    size: f32,
    username: &str,
    avatar: Option<&SkinHeadAvatar>,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let fallback;
        let resolved = match avatar {
            Some(av) if av.rgba.len() == SkinHeadAvatar::BYTE_LEN => av,
            _ => {
                fallback = generate_offline_geometric_avatar(username);
                &fallback
            }
        };
        paint_skin_head_in_rect(ui.painter(), rect, resolved);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avatar_to_color_image_produces_8x8_nearest_neighbor_source() {
        let avatar = generate_offline_geometric_avatar("PlayerOne");
        let img = avatar_to_color_image(&avatar);
        assert_eq!(img.size, [8, 8]);
        assert_eq!(img.pixels.len(), 64);
    }

    #[test]
    fn vector_icons_render_without_panicking_in_headless_context() {
        let ctx = Context::default();
        let all_icons = [
            VectorIcon::Play,
            VectorIcon::Stop,
            VectorIcon::Check,
            VectorIcon::Verify,
            VectorIcon::Folder,
            VectorIcon::Plus,
            VectorIcon::Trash,
            VectorIcon::Search,
            VectorIcon::Layers,
            VectorIcon::Catalog,
            VectorIcon::User,
            VectorIcon::Cpu,
            VectorIcon::Settings,
            VectorIcon::Refresh,
            VectorIcon::Copy,
            VectorIcon::ChevronRight,
            VectorIcon::ChevronDown,
            VectorIcon::Warning,
            VectorIcon::Shield,
        ];

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for icon in all_icons {
                    let _ = primary_emerald_button(ui, Some(icon), "Action");
                    let _ = secondary_glass_button(ui, Some(icon), "Secondary");
                }
                version_badge(ui, "v0.1.0", ACCENT_EMERALD);
                status_dot(ui, ACCENT_EMERALD, "Ready");
                let _ = paint_skin_head_avatar(ui, 36.0, "OfflineTester", None);
            });
        });
    }
}
