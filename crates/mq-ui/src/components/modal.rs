//! Centered modal dialog container with animated backdrop, 8px panel, and Esc dismiss.

use egui::{Color32, Context, Frame, LayerId, Margin, Order, Stroke, Ui};

use crate::components::registry::{register_rect, ElementKind, ElementMeta};
use crate::theme::{Tokens, RADIUS_CARD};

pub fn render_modal_container<R>(
    ctx: &Context,
    tokens: &Tokens,
    title: &str,
    max_width: f32,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let modal_id = egui::Id::new(("mq_modal_container", title));
    let anim = crate::animation::animate_modal_presence(ctx, modal_id, true);
    let screen_rect = ctx.screen_rect();
    let area_id = modal_id.with("window");
    ctx.memory_mut(|memory| memory.set_modal_layer(LayerId::new(Order::Foreground, area_id)));
    let backdrop_a = (anim.backdrop_alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    egui::Area::new(modal_id.with("backdrop"))
        .order(Order::Middle)
        .fixed_pos(screen_rect.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen_rect.size(), egui::Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(backdrop_a));
        });
    let modal_width = max_width
        .max(1.0)
        .min((screen_rect.width() - 24.0).max(1.0));
    let body_height = (screen_rect.height() - 110.0).max(1.0);
    let predicted_height = ctx
        .memory(|m| m.area_rect(area_id))
        .map_or(240.0, |r| r.height());
    let modal_pos = egui::pos2(
        screen_rect.center().x - modal_width / 2.0,
        (screen_rect.center().y - predicted_height / 2.0).max(screen_rect.top() + 8.0),
    );

    let style = crate::theme_styles::ThemeStyleParams::active(ctx);
    let modal_r = if style.refraction_border {
        egui::CornerRadius::same(24)
    } else {
        style.modal_corner_radius(RADIUS_CARD)
    };
    let frame = if style.refraction_border {
        Frame::new()
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(modal_r)
            .inner_margin(Margin::same(20))
    } else {
        Frame::new()
            .fill(style.modal_fill(tokens))
            .stroke(Stroke::new(1.0_f32, tokens.border_strong))
            .corner_radius(modal_r)
            .inner_margin(Margin::same(20))
    };

    let area = egui::Area::new(area_id)
        .order(Order::Foreground)
        .fade_in(false)
        .constrain_to(screen_rect.shrink(4.0))
        .fixed_pos(modal_pos);

    let start_idx = ctx.graphics(|g| {
        g.get(LayerId::new(Order::Foreground, area_id))
            .map_or(0, |l| l.next_idx().0)
    });

    let predicted_center = ctx.memory(|m| m.area_rect(area_id)).map_or_else(
        || egui::pos2(screen_rect.center().x, modal_pos.y + 120.0),
        |r| r.center(),
    );
    let pre_xform = egui::emath::TSTransform {
        scaling: anim.scale,
        translation: predicted_center.to_vec2() * (1.0 - anim.scale)
            + egui::vec2(0.0, anim.offset_y),
    };
    crate::animation::push_visual_transform(ctx, pre_xform, anim.alpha);

    let area_resp = area.show(ctx, |ui| {
        ui.set_width(modal_width);
        let resp = if style.refraction_border {
            let modal_layer_id = ui.layer_id();
            let bg_slot = ui.painter().add(egui::Shape::Noop);
            let mut prepared = frame.begin(ui);
            crate::theme_styles::push_glass_panel_scope(prepared.content_ui.ctx());
            prepared.content_ui.label(
                egui::RichText::new(title)
                    .size(17.0)
                    .strong()
                    .color(tokens.text),
            );
            prepared.content_ui.add_space(16.0);
            let inner = egui::ScrollArea::vertical()
                .id_salt(area_id.with("body"))
                .max_height(body_height)
                .show(&mut prepared.content_ui, add_contents)
                .inner;
            crate::theme_styles::pop_glass_panel_scope(prepared.content_ui.ctx());
            let frame_resp = prepared.end(ui);

            let panel_start = ui
                .ctx()
                .graphics(|g| g.get(modal_layer_id).map_or(0, |l| l.next_idx().0));
            crate::theme_styles::paint_glass_panel_ex(
                ui.ctx(),
                ui.painter(),
                frame_resp.rect,
                modal_r,
                &style,
                Color32::from_rgba_unmultiplied(12, 14, 24, 117),
                32.0,
                26.0,
                2.0,
                0.0,
                true,
            );
            let panel_end = ui
                .ctx()
                .graphics(|g| g.get(modal_layer_id).map_or(0, |l| l.next_idx().0));
            if panel_end > panel_start {
                let mut bg_shapes = Vec::with_capacity(panel_end - panel_start);
                ui.ctx().graphics_mut(|g| {
                    let list = g.entry(modal_layer_id);
                    for i in panel_start..panel_end {
                        list.mutate_shape(egui::layers::ShapeIdx(i), |cs| {
                            bg_shapes.push(std::mem::replace(&mut cs.shape, egui::Shape::Noop));
                        });
                    }
                });
                ui.painter().set(bg_slot, egui::Shape::Vec(bg_shapes));
            }
            egui::InnerResponse::new(inner, frame_resp)
        } else {
            crate::theme_styles::show_themed_card(
                ui,
                frame,
                modal_r,
                egui::Id::new("mq_modal_glass_card"),
                &style,
                tokens,
                |ui| {
                    ui.label(
                        egui::RichText::new(title)
                            .size(17.0)
                            .strong()
                            .color(tokens.text),
                    );
                    ui.add_space(16.0);
                    egui::ScrollArea::vertical()
                        .id_salt(area_id.with("body"))
                        .max_height(body_height)
                        .show(ui, add_contents)
                        .inner
                },
            )
        };
        register_rect(
            ui,
            resp.response.id,
            resp.response.rect,
            true,
            false,
            false,
            ElementMeta::new(ElementKind::Modal)
                .label(title)
                .text(title)
                .interactive(false)
                .fg(tokens.text)
                .bg(tokens.bg_surface),
        );
        resp.inner
    });

    crate::animation::pop_visual_transform(ctx);

    let layer_id = area_resp.response.layer_id;
    let end_idx = ctx.graphics(|g| g.get(layer_id).map_or(0, |l| l.next_idx().0));
    let actual_center = area_resp.response.rect.center();
    let actual_xform = egui::emath::TSTransform {
        scaling: anim.scale,
        translation: actual_center.to_vec2() * (1.0 - anim.scale) + egui::vec2(0.0, anim.offset_y),
    };
    crate::animation::adjust_paint_list_opacity(ctx, layer_id, start_idx, end_idx, anim.alpha);
    if actual_xform != egui::emath::TSTransform::IDENTITY && end_idx > start_idx {
        ctx.graphics_mut(|g| {
            g.entry(layer_id).transform_range(
                egui::layers::ShapeIdx(start_idx),
                egui::layers::ShapeIdx(end_idx),
                actual_xform,
            );
        });
    }

    Some(area_resp.inner)
}
