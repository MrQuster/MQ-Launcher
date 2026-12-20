//! Segmented switch component for toggling view modes (grid/list) and display options.

use egui::{CursorIcon, Response, Sense, Stroke, Ui, Vec2};

use crate::components::registry::{icon_tech_name, register_widget, ElementKind, ElementMeta};
use crate::theme::{Tokens, RADIUS_BUTTON};
use crate::widgets::{paint_vector_icon, VectorIcon};

pub struct SegmentedOption<T: PartialEq + Clone> {
    pub value: T,
    pub label: String,
    pub icon: Option<VectorIcon>,
    pub tooltip: Option<String>,
}

impl<T: PartialEq + Clone> SegmentedOption<T> {
    pub fn new(value: T, label: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
            icon: None,
            tooltip: None,
        }
    }

    pub fn with_icon(mut self, icon: VectorIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn with_tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }
}

pub fn segmented_switch<T: PartialEq + Clone>(
    ui: &mut Ui,
    tokens: &Tokens,
    selected: &mut T,
    options: &[SegmentedOption<T>],
) -> Response {
    let height = 32.0;
    let mut total_width = 0.0;
    let mut widths = Vec::with_capacity(options.len());

    for opt in options {
        let mut w = 16.0;
        if opt.icon.is_some() {
            w += 18.0;
        }
        if !opt.label.is_empty() {
            let text_w = ui
                .painter()
                .layout_no_wrap(
                    opt.label.to_owned(),
                    egui::FontId::proportional(12.5),
                    tokens.text,
                )
                .size()
                .x;
            w += text_w + 16.0;
        }
        w = w.max(34.0);
        widths.push(w);
        total_width += w;
    }

    let (outer_rect, mut main_resp) =
        ui.allocate_exact_size(Vec2::new(total_width, height), Sense::hover());
    let style = crate::theme_styles::ThemeStyleParams::active(ui.ctx());
    let outer_radius = style.control_corner_radius(height, RADIUS_BUTTON);
    let inner_radius = style.control_corner_radius(height - 6.0, RADIUS_BUTTON - 1_u8);
    let hover_radius = style.control_corner_radius(height - 6.0, RADIUS_BUTTON - 2_u8);
    let painter = ui.painter();

    if style.refraction_border {
        crate::theme_styles::paint_glass_panel_ex(
            ui.ctx(),
            painter,
            outer_rect,
            outer_radius,
            &style,
            egui::Color32::from_rgba_unmultiplied(12, 14, 20, 24),
            28.0,
            22.0,
            0.0,
            0.0,
            false,
        );
    } else {
        painter.rect(
            outer_rect,
            outer_radius,
            tokens.bg_input,
            Stroke::new(1.0_f32, tokens.border),
            egui::StrokeKind::Inside,
        );
    }

    let active_pill_slot = painter.add(egui::Shape::Noop);
    let mut selected_seg_rect: Option<egui::Rect> = None;

    let drag_key = main_resp.id.with("mq_segmented_drag_x");
    let mut drag_x = if style.refraction_border {
        ui.ctx()
            .data(|d| d.get_temp::<Option<f32>>(drag_key))
            .flatten()
    } else {
        None
    };
    let mut drag_ended = false;
    let mut is_dragging = false;
    let mut seg_rects = Vec::with_capacity(options.len());

    let mut current_x = outer_rect.left();
    for (i, opt) in options.iter().enumerate() {
        let seg_w = widths[i];
        let seg_rect = egui::Rect::from_min_size(
            egui::pos2(current_x, outer_rect.top()),
            Vec2::new(seg_w, height),
        );
        seg_rects.push(seg_rect);
        let is_selected = opt.value == *selected;
        let item_id = ui.make_persistent_id(format!("seg_{i}_{}", opt.label));
        let sense = if style.refraction_border {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let item_resp = ui.interact(seg_rect, item_id, sense);

        if style.refraction_border {
            if item_resp.dragged() {
                is_dragging = true;
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                if let Some(pos) = item_resp.interact_pointer_pos() {
                    drag_x = Some(pos.x);
                }
            } else if item_resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if item_resp.drag_stopped() {
                drag_ended = true;
                if let Some(pos) = item_resp.interact_pointer_pos() {
                    drag_x = Some(pos.x);
                }
            } else if item_resp.clicked() {
                *selected = opt.value.clone();
                main_resp.mark_changed();
            }
        } else {
            if item_resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if item_resp.clicked() {
                *selected = opt.value.clone();
                main_resp.mark_changed();
            }
        }

        if let Some(ref tt) = opt.tooltip {
            item_resp.clone().on_hover_text(tt);
        }

        let anim = crate::animation::animate_interaction(
            ui.ctx(),
            item_id.with("seg_anim"),
            item_resp.hovered(),
            item_resp.is_pointer_button_down_on(),
        );
        let active_t = crate::animation::animate_spring_bool(
            ui.ctx(),
            item_id.with("seg_active"),
            is_selected,
            crate::animation::SpringConfig::snappy(),
        );

        if is_selected {
            selected_seg_rect = Some(seg_rect);
        } else if anim.hover_t > 0.02 {
            if style.refraction_border {
                painter.rect_filled(
                    seg_rect.shrink(3.0),
                    hover_radius,
                    egui::Color32::from_rgba_unmultiplied(
                        255,
                        255,
                        255,
                        (20.0 * anim.hover_t).round() as u8,
                    ),
                );
            } else {
                painter.rect(
                    seg_rect.shrink(2.0),
                    hover_radius,
                    tokens.bg_surface.gamma_multiply(0.55 * anim.hover_t),
                    Stroke::NONE,
                    egui::StrokeKind::Inside,
                );
            }
        }

        let fg = crate::theme_styles::lerp_rgba(
            tokens.text_muted,
            tokens.text,
            active_t.max(anim.hover_t),
        );

        if let Some(icon) = opt.icon {
            let icon_pos = if opt.label.is_empty() {
                seg_rect.center() - Vec2::splat(8.0)
            } else {
                egui::pos2(seg_rect.left() + 8.0, seg_rect.center().y - 8.0)
            };
            let icon_rect = egui::Rect::from_min_size(icon_pos, Vec2::splat(16.0));
            paint_vector_icon(painter, icon_rect, icon, fg);
        }

        if !opt.label.is_empty() {
            let text_pos = if opt.icon.is_some() {
                egui::pos2(seg_rect.left() + 28.0, seg_rect.center().y)
            } else {
                seg_rect.center()
            };
            painter.text(
                text_pos,
                if opt.icon.is_some() {
                    egui::Align2::LEFT_CENTER
                } else {
                    egui::Align2::CENTER_CENTER
                },
                &opt.label,
                egui::FontId::proportional(12.5),
                fg,
            );
        }

        let seg_bg = if is_selected {
            tokens.bg_surface_hover
        } else {
            tokens.bg_input
        };
        let mut meta = ElementMeta::new(ElementKind::SegmentedOption)
            .label(&opt.label)
            .text(&opt.label)
            .tooltip_opt(opt.tooltip.as_deref())
            .active(is_selected)
            .fg(fg)
            .bg(seg_bg);
        if let Some(icon) = opt.icon {
            meta = meta.tech_name(icon_tech_name(icon));
        }
        register_widget(ui, &item_resp, meta);

        current_x += seg_w;
    }

    if style.refraction_border {
        if drag_ended {
            if let Some(release_x) = drag_x.take() {
                if let Some((best_idx, _)) =
                    seg_rects.iter().enumerate().min_by(|(_, a), (_, b)| {
                        (a.center().x - release_x)
                            .abs()
                            .total_cmp(&(b.center().x - release_x).abs())
                    })
                {
                    if options[best_idx].value != *selected {
                        *selected = options[best_idx].value.clone();
                        main_resp.mark_changed();
                    }
                    selected_seg_rect = Some(seg_rects[best_idx]);
                }
            }
            ui.ctx().data_mut(|d| d.remove::<Option<f32>>(drag_key));
        } else if is_dragging {
            ui.ctx().data_mut(|d| d.insert_temp(drag_key, drag_x));
        } else if drag_x.is_some() {
            drag_x = None;
            ui.ctx().data_mut(|d| d.remove::<Option<f32>>(drag_key));
        }
    }

    if let Some(target_seg) = selected_seg_rect {
        if style.refraction_border {
            let mut target_inner = target_seg.shrink(3.0);
            if let Some(dx) = drag_x {
                let lens_w = target_inner.width();
                let min_left = outer_rect.left() + 3.0;
                let max_left = (outer_rect.right() - 3.0 - lens_w).max(min_left);
                let left = (dx - lens_w * 0.5).clamp(min_left, max_left);
                target_inner = egui::Rect::from_min_size(
                    egui::pos2(left, target_inner.top()),
                    target_inner.size(),
                );
            }
            let (anim_rect, speed) = crate::animation::animate_spring_rect_with_velocity(
                ui.ctx(),
                main_resp.id.with("mq_segmented_pill"),
                target_inner,
                crate::animation::SpringConfig::liquid_glass_rect(),
            );
            let move_t = if is_dragging {
                1.0
            } else {
                (speed / 450.0).clamp(0.0, 1.0)
            };
            let mag = 1.12 + 0.13 * move_t;
            let lens_rect =
                anim_rect.expand2(Vec2::new(anim_rect.width() * 0.045 * move_t, 3.0 * move_t));
            let lens_radius = style.control_corner_radius(lens_rect.height(), inner_radius);
            let tint = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 28);
            let mut shapes = Vec::new();
            crate::theme_styles::collect_glass_lens_shapes(
                ui.ctx(),
                lens_rect,
                lens_radius,
                &style,
                tint,
                12.0,
                14.0,
                mag,
                &mut shapes,
            );
            if !shapes.is_empty() {
                ui.painter().set(active_pill_slot, egui::Shape::Vec(shapes));
            }
        } else {
            let target_inner = target_seg.shrink(1.5);
            let anim_rect = crate::animation::animate_spring_rect(
                ui.ctx(),
                ui.id().with("mq_segmented_pill"),
                target_inner,
                crate::animation::SpringConfig::rect(),
            );
            let shape = egui::Shape::Rect(egui::epaint::RectShape::new(
                anim_rect,
                inner_radius,
                tokens.bg_surface_hover,
                Stroke::new(1.0_f32, tokens.border_strong),
                egui::StrokeKind::Inside,
            ));
            ui.painter().set(active_pill_slot, shape);
        }
    }

    main_resp
}
