#![deny(clippy::await_holding_lock)]
//! Global application settings & Customization Studio. Zero emojis!

use egui::{Color32, CornerRadius, Pos2, RichText, ScrollArea, Stroke, StrokeKind, Ui, Vec2};
use mq_core::{BackgroundStyle, GuiBackend, LaunchAction, ThemeConfig, ThemePreset, UiDensity};
use mq_meta::{find_mc_locale, search_mc_locales};

use crate::components::registry::{register_widget, ElementKind, ElementMeta};
use crate::components::{segmented_switch, SegmentedOption};
use crate::i18n::{tr, Language};
use crate::state::UiState;
use crate::theme::{
    apply_theme, blend_color, rgb_to_c32, solid_card_frame_with_config, Tokens, ACCENT_COBALT,
    CALM_ACCENT_PRESETS, RADIUS_TAG,
};
use crate::theme_styles::{
    is_inside_glass_panel, paint_glass_fill_pill, paint_glass_lens, paint_glass_panel_ex,
    paint_thick_glass_slab, pop_split_compare_x, push_split_compare_x, show_themed_card,
    ThemeStyleParams,
};
use crate::widgets::{
    accent_button, paint_vector_icon, primary_emerald_button, secondary_glass_button,
    smooth_toggle, tag_pill, version_badge, VectorIcon,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsSection {
    Customization,
    Launch,
    Localization,
    NetworkAndApi,
    Catalog,
    Updates,
    About,
}

impl SettingsSection {
    const fn tab_index(self) -> i32 {
        match self {
            Self::Customization => 0,
            Self::Launch => 1,
            Self::Localization => 2,
            Self::NetworkAndApi => 3,
            Self::Catalog => 4,
            Self::Updates => 5,
            Self::About => 6,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GlassCompareMode {
    #[default]
    Glass,
    Split,
    Blur,
}

pub struct SettingsView {
    pub active_section: Option<SettingsSection>,
    pub theme_export_path: String,
    pub theme_import_path: String,
    pub mc_locale_search: String,
    pub mc_locale_dropdown_open: bool,
    pub update_check_result: Option<String>,
    pub is_checking_update: bool,
    pub is_downloading_update: bool,
    pub update_progress: f32,
    pub available_update: Option<mq_update::ReleaseAssetInfo>,
    pub confirm_uninstall: bool,
    pub uninstall_purge_data: bool,
    pub glass_compare_mode: GlassCompareMode,
    pub glass_split_frac: f32,
    pub(crate) preview_toggle: bool,
    pub(crate) preview_slider: f32,
    pub(crate) preview_seg: u8,
}

impl Default for SettingsView {
    fn default() -> Self {
        Self {
            active_section: None,
            theme_export_path: String::new(),
            theme_import_path: String::new(),
            mc_locale_search: String::new(),
            mc_locale_dropdown_open: false,
            update_check_result: None,
            is_checking_update: false,
            is_downloading_update: false,
            update_progress: 0.0,
            available_update: None,
            confirm_uninstall: false,
            uninstall_purge_data: false,
            glass_compare_mode: GlassCompareMode::Glass,
            glass_split_frac: 0.5,
            preview_toggle: true,
            preview_slider: 68.0,
            preview_seg: 0,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn liquid_glass_slider(
    ui: &mut Ui,
    id_source: impl std::hash::Hash,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    decimals: usize,
    suffix: &str,
    tokens: &Tokens,
    style: &ThemeStyleParams,
    width: f32,
) -> egui::Response {
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(f32::EPSILON);
    let clamped_val = if value.is_finite() {
        (*value).clamp(min, max)
    } else {
        min
    };
    if (clamped_val - *value).abs() > f32::EPSILON || !value.is_finite() {
        *value = clamped_val;
    }

    let id = ui.make_persistent_id(id_source);
    // Reserve room for the numeric readout, including on compact windows.
    let track_w = width.min((ui.available_width() - 58.0).max(30.0)).max(30.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let (rect, mut resp) =
            ui.allocate_exact_size(Vec2::new(track_w, 28.0), egui::Sense::click_and_drag());
        let thumb_base = 28.0_f32;
        let travel = (rect.width() - thumb_base).max(1.0);
        let travel_left = rect.left() + thumb_base * 0.5;

        if resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if (resp.clicked() || resp.dragged()) && ui.is_enabled() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let t = ((pos.x - travel_left) / travel).clamp(0.0, 1.0);
                let next = (min + t * span).clamp(min, max);
                if (next - *value).abs() > 1e-4 {
                    *value = next;
                    resp.mark_changed();
                }
            }
        }

        // The custom painted slider must remain operable with the keyboard.
        if resp.has_focus() && ui.is_enabled() {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    resp.id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            let (left, right, home, end) = ui.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::Home),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::End),
                )
            });
            let step = (span / 100.0).max(10.0_f32.powi(-(decimals.min(6) as i32)));
            let next = if home {
                min
            } else if end {
                max
            } else if left {
                (*value - step).max(min)
            } else if right {
                (*value + step).min(max)
            } else {
                *value
            };
            if (next - *value).abs() > f32::EPSILON {
                *value = next;
                resp.mark_changed();
            }
        }
        let frac = ((*value - min) / span).clamp(0.0, 1.0);
        let anim_frac = crate::animation::animate_spring_f32(
            ui.ctx(),
            id.with("frac"),
            frac,
            crate::animation::SpringConfig::liquid_glass(),
        )
        .clamp(0.0, 1.0);
        let disp_frac = if resp.dragged() { frac } else { anim_frac };
        let grab_t = crate::animation::animate_spring_bool(
            ui.ctx(),
            id.with("grab"),
            resp.is_pointer_button_down_on() || resp.dragged(),
            crate::animation::SpringConfig::liquid_glass(),
        )
        .clamp(0.0, 1.0);

        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            if resp.has_focus() {
                p.rect_stroke(
                    rect.expand(2.0),
                    CornerRadius::same(16),
                    Stroke::new(1.0_f32, tokens.accent),
                    StrokeKind::Inside,
                );
            }
            let cy = rect.center().y;
            let track_h = 5.0_f32;
            let track_rect = egui::Rect::from_min_max(
                Pos2::new(rect.left(), cy - track_h * 0.5),
                Pos2::new(rect.right(), cy + track_h * 0.5),
            );
            let thumb_cx = travel_left + travel * disp_frac;
            let fill_rect = egui::Rect::from_min_max(
                Pos2::new(rect.left(), cy - track_h * 0.5),
                Pos2::new(thumb_cx.max(rect.left() + track_h), cy + track_h * 0.5),
            );

            paint_glass_fill_pill(
                ui.ctx(),
                p,
                track_rect,
                Color32::from_rgba_unmultiplied(255, 255, 255, 72),
            );
            if disp_frac > 0.005 {
                paint_glass_fill_pill(ui.ctx(), p, fill_rect, tokens.accent);
            }

            let thumb_w = thumb_base + 6.0 * grab_t;
            let thumb_h = thumb_base + 4.0 * grab_t;
            let thumb_rect =
                egui::Rect::from_center_size(Pos2::new(thumb_cx, cy), Vec2::new(thumb_w, thumb_h));
            let thumb_r = CornerRadius::same((thumb_h * 0.5).round().clamp(6.0, 24.0) as u8);
            paint_glass_lens(
                ui.ctx(),
                p,
                thumb_rect,
                thumb_r,
                style,
                Color32::TRANSPARENT,
                12.0,
                13.0,
                1.35 + 0.12 * grab_t,
            );
        }

        let readout = format!("{:.decimals$}{suffix}", *value);
        let on_open_stage = !is_inside_glass_panel(ui.ctx());
        let readout_fg = if on_open_stage {
            Color32::from_rgb(0xF4, 0xF4, 0xF1)
        } else {
            tokens.text_muted
        };
        if on_open_stage {
            let galley =
                ui.painter()
                    .layout_no_wrap(readout, egui::FontId::monospace(12.0), readout_fg);
            let (box_rect, _) = ui.allocate_exact_size(Vec2::new(48.0, 20.0), egui::Sense::hover());
            let text_rect = egui::Rect::from_center_size(box_rect.center(), galley.size());
            paint_caption_backdrop(
                ui.painter(),
                text_rect,
                style.liquid_glass.backdrop.is_bright(),
            );
            ui.painter().galley(text_rect.min, galley, readout_fg);
        } else {
            ui.add_sized(
                Vec2::new(48.0, 20.0),
                egui::Label::new(
                    RichText::new(readout)
                        .color(readout_fg)
                        .monospace()
                        .size(12.0),
                ),
            );
        }
        resp
    })
    .inner
}

fn paint_caption_backdrop(painter: &egui::Painter, text_rect: egui::Rect, is_bright_bg: bool) {
    let alpha = if is_bright_bg { 165 } else { 110 };
    painter.rect_filled(
        text_rect.expand2(Vec2::new(9.0, 3.0)),
        CornerRadius::same(10),
        Color32::from_rgba_unmultiplied(10, 12, 16, alpha),
    );
}

#[inline]
const fn tr_set(is_en: bool, ru: &'static str, en: &'static str) -> &'static str {
    if is_en {
        en
    } else {
        ru
    }
}

fn is_latin_or_cyrillic_only(s: &str) -> bool {
    s.chars().all(|c| {
        c.is_ascii()
            || ('\u{00A0}'..='\u{024F}').contains(&c)
            || ('\u{0400}'..='\u{04FF}').contains(&c)
            || matches!(c, '–' | '—' | '•' | '·' | '«' | '»' | '’' | '‘' | '“' | '”')
    })
}

fn format_mc_locale_clean(loc: &mq_meta::McLocaleInfo) -> String {
    if is_latin_or_cyrillic_only(loc.name) && is_latin_or_cyrillic_only(loc.region) {
        loc.display_label()
    } else {
        format!("{} [{}]", loc.english_name, loc.code)
    }
}

impl SettingsView {
    /// Applies pending update check, download progress, and error responses into `SettingsView`.
    /// Called every frame from `MqApp::drain_background_and_ipc` regardless of the active tab.
    pub fn apply_pending_update_events(&mut self, state: &mut UiState) {
        if let Some(res) = state.pending_update_check.take() {
            self.is_checking_update = false;
            match res {
                Ok(Some(info)) => {
                    self.update_check_result =
                        Some(format!("Найдена новая версия: v{}", info.version));
                    self.available_update = Some(info);
                }
                Ok(None) => {
                    self.available_update = None;
                    self.update_check_result =
                        Some("У вас установлена самая актуальная версия лаунчера.".to_string());
                }
                Err(e) => {
                    self.available_update = None;
                    self.update_check_result = Some(format!("Ошибка проверки обновлений: {e}"));
                }
            }
        }
        if let Some(frac) = state.pending_update_progress.take() {
            self.update_progress = if frac.is_finite() {
                frac.clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        if let Some(err) = state.pending_update_error.take() {
            self.is_downloading_update = false;
            self.update_progress = 0.0;
            self.update_check_result = Some(format!("Ошибка установки обновления: {err}"));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, state: &mut UiState) {
        let tokens = Tokens::from_config(&state.config.theme);
        let style = ThemeStyleParams::active(ui.ctx());
        let current_section = match self
            .active_section
            .unwrap_or(SettingsSection::Customization)
        {
            SettingsSection::Catalog => SettingsSection::Customization,
            other => other,
        };
        let lang = state.config.launcher_locale.clone();
        let is_en = lang.starts_with("en");

        let indicator_slot = ui.painter().add(egui::Shape::Noop);
        let mut active_tab_rect: Option<egui::Rect> = None;

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(12.0, 6.0);
            ui.heading(
                RichText::new(tr("tab_settings", &lang))
                    .color(tokens.text)
                    .strong(),
            );
            if primary_emerald_button(ui, Some(VectorIcon::Check), tr("btn_save", &lang)).clicked()
            {
                save_settings(ui, state, is_en);
            }
        });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);

            // Sub-navigation tabs
            let sub_tabs = [
                (
                    SettingsSection::Customization,
                    tr("settings_customization", &lang),
                ),
                (SettingsSection::Launch, tr("settings_launch", &lang)),
                (
                    SettingsSection::Localization,
                    tr("settings_language", &lang),
                ),
                (
                    SettingsSection::NetworkAndApi,
                    tr("settings_network", &lang),
                ),
                (SettingsSection::Updates, tr("settings_updates", &lang)),
                (SettingsSection::About, tr("settings_about", &lang)),
            ];
            for (sec, title) in sub_tabs {
                let is_sel = current_section == sec;
                let font_id = egui::FontId::proportional(13.0);
                let text_w = ui
                    .painter()
                    .layout_no_wrap(title.to_owned(), font_id.clone(), tokens.text)
                    .size()
                    .x;
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(text_w + 20.0, 28.0), egui::Sense::click());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let anim = crate::animation::animate_interaction(
                    ui.ctx(),
                    resp.id.with("settings_tab_anim"),
                    resp.hovered(),
                    resp.is_pointer_button_down_on(),
                );
                let active_t = crate::animation::animate_spring_bool(
                    ui.ctx(),
                    resp.id.with("settings_tab_sel"),
                    is_sel,
                    crate::animation::SpringConfig::snappy(),
                );
                let visual_rect = if is_sel {
                    rect
                } else {
                    anim.transform_rect(rect)
                };
                if !is_sel && anim.hover_t > 0.02 {
                    let tab_r = style
                        .control_corner_radius(visual_rect.height(), crate::theme::RADIUS_BUTTON);
                    ui.painter().rect_filled(
                        visual_rect,
                        tab_r,
                        tokens.bg_surface_hover.gamma_multiply(0.50 * anim.hover_t),
                    );
                }
                let fg = crate::theme_styles::lerp_rgba(
                    tokens.text_muted,
                    tokens.text,
                    active_t.max(anim.hover_t),
                );
                ui.painter().text(
                    visual_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    title,
                    font_id,
                    fg,
                );
                if is_sel {
                    active_tab_rect = Some(rect);
                }
                register_widget(
                    ui,
                    &resp,
                    ElementMeta::new(ElementKind::Tab)
                        .label(title)
                        .text(title)
                        .active(is_sel)
                        .fg(fg)
                        .bg(tokens.bg_app),
                );
                if resp.clicked() {
                    self.active_section = Some(sec);
                }
            }
        });

        if let Some(target_rect) = active_tab_rect {
            let anim_rect = crate::animation::animate_spring_rect(
                ui.ctx(),
                egui::Id::new("mq_settings_tab_pill"),
                target_rect,
                crate::animation::SpringConfig::rect(),
            );
            let pill_r =
                style.control_corner_radius(anim_rect.height(), crate::theme::RADIUS_BUTTON);
            if style.refraction_border {
                let mut shapes = Vec::new();
                crate::theme_styles::collect_tinted_glass_pill_shapes(
                    ui.ctx(),
                    anim_rect,
                    pill_r,
                    &style,
                    &tokens,
                    crate::theme::blend_color(tokens.bg_surface_hover, tokens.accent, 0.24),
                    0.75,
                    &mut shapes,
                );
                if !shapes.is_empty() {
                    ui.painter().set(indicator_slot, egui::Shape::Vec(shapes));
                }
            } else {
                let pill_fill = crate::theme::blend_color(tokens.bg_surface, tokens.accent, 0.16);
                ui.painter().set(
                    indicator_slot,
                    egui::Shape::Rect(egui::epaint::RectShape::new(
                        anim_rect,
                        pill_r,
                        pill_fill,
                        Stroke::new(1.0_f32, tokens.accent),
                        StrokeKind::Inside,
                    )),
                );
            }
        }

        ui.add_space(8.0);
        ui.separator();
        ui.add_space(8.0);

        ScrollArea::vertical()
            // Each tab has its own scroll position: entering a new settings
            // page never inherits the bottom of the customization studio.
            .id_salt(("settings_scroll_area", current_section.tab_index()))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                crate::animation::render_tab_transition(
                    ui,
                    "mq_settings_sec_transition",
                    current_section,
                    current_section.tab_index(),
                    true,
                    |ui| match current_section {
                        SettingsSection::Customization => {
                            self.render_customization_studio(ui, state);
                        }
                        SettingsSection::Launch => self.render_launch_settings(ui, state),
                        SettingsSection::Localization => {
                            self.render_localization_settings(ui, state);
                        }
                        SettingsSection::NetworkAndApi => {
                            self.render_network_api_settings(ui, state);
                        }
                        SettingsSection::Updates => self.render_updates_settings(ui, state),
                        SettingsSection::About => self.render_about_settings(ui, state),
                        _ => self.render_customization_studio(ui, state),
                    },
                );

                ui.add_space(16.0);
            });
    }

    fn render_customization_studio(&mut self, ui: &mut Ui, state: &mut UiState) {
        let tokens = Tokens::from_config(&state.config.theme);
        let style = ThemeStyleParams::from_config(&state.config.theme);
        let card_r = style.card_corner_radius(state.config.theme.corner_radius);
        let card = solid_card_frame_with_config(&tokens, &state.config.theme)
            .inner_margin(egui::Margin::same(16));

        fn choice_chip(ui: &mut Ui, tokens: &Tokens, selected: bool, label: &str) -> bool {
            let style = ThemeStyleParams::active(ui.ctx());
            let chip_r = style.control_corner_radius(26.0, RADIUS_TAG);
            let sel_fill = blend_color(
                tokens.bg_surface,
                tokens.accent,
                if tokens.is_light() { 0.16 } else { 0.22 },
            );
            let font_id = egui::FontId::proportional(12.5);
            let text_w = ui
                .painter()
                .layout_no_wrap(label.to_owned(), font_id.clone(), tokens.text)
                .size()
                .x;
            let desired = Vec2::new(text_w + 20.0, 26.0);
            let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let anim = crate::animation::animate_interaction(
                ui.ctx(),
                resp.id.with("choice_chip_anim"),
                resp.hovered(),
                resp.is_pointer_button_down_on(),
            );
            let sel_t = crate::animation::animate_spring_bool(
                ui.ctx(),
                resp.id.with("choice_chip_sel"),
                selected,
                crate::animation::SpringConfig::snappy(),
            );
            let visual_rect = anim.transform_rect(rect);
            let fill = crate::theme_styles::lerp_rgba(tokens.bg_input, sel_fill, sel_t);
            let stroke = crate::theme_styles::lerp_rgba(
                tokens.border,
                tokens.accent,
                sel_t.max(anim.press_t * 0.5),
            );
            let fg = crate::theme_styles::lerp_rgba(
                tokens.text_muted,
                tokens.text,
                sel_t.max(anim.hover_t),
            );
            if ui.is_rect_visible(rect) {
                let p = ui.painter();
                let galley = p.layout_no_wrap(label.to_owned(), font_id, fg);
                if style.refraction_border {
                    if selected || sel_t > 0.35 {
                        crate::theme_styles::paint_tinted_glass_pill(
                            ui.ctx(),
                            p,
                            visual_rect,
                            chip_r,
                            &style,
                            tokens,
                            fill,
                            (0.65 + 0.25 * anim.hover_t).min(1.0),
                        );
                    } else {
                        crate::theme_styles::paint_glass_surface_overlay(
                            ui.ctx(),
                            p,
                            visual_rect,
                            chip_r,
                            &style,
                            tokens,
                            0.20 + 0.52 * anim.hover_t,
                            true,
                        );
                    }
                } else {
                    let hov_fill = crate::theme_styles::lerp_rgba(
                        fill,
                        tokens.bg_surface_hover,
                        anim.hover_t * 0.5,
                    );
                    p.rect_filled(visual_rect, chip_r, hov_fill);
                    p.rect_stroke(
                        visual_rect,
                        chip_r,
                        Stroke::new(1.0_f32, stroke),
                        StrokeKind::Inside,
                    );
                }
                p.galley(
                    Pos2::new(
                        visual_rect.center().x - galley.size().x * 0.5,
                        visual_rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    fg,
                );
            }
            register_widget(
                ui,
                &resp,
                ElementMeta::new(ElementKind::Chip)
                    .label(label)
                    .text(label)
                    .active(selected)
                    .fg(fg)
                    .bg(fill),
            );
            resp.clicked()
        }

        fn accent_swatch_chip(
            ui: &mut Ui,
            tokens: &Tokens,
            name: &str,
            primary: [u8; 3],
            selected: bool,
        ) -> bool {
            let style = ThemeStyleParams::active(ui.ctx());
            let chip_r = style.control_corner_radius(28.0, RADIUS_TAG);
            let swatch = rgb_to_c32(primary);
            let font_id = egui::FontId::proportional(12.5);
            let text_w = ui
                .painter()
                .layout_no_wrap(name.to_owned(), font_id.clone(), tokens.text)
                .size()
                .x;
            let desired = Vec2::new(10.0 + 12.0 + 6.0 + text_w + 10.0, 28.0);
            let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let anim = crate::animation::animate_interaction(
                ui.ctx(),
                resp.id.with("swatch_chip_anim"),
                resp.hovered(),
                resp.is_pointer_button_down_on(),
            );
            let sel_t = crate::animation::animate_spring_bool(
                ui.ctx(),
                resp.id.with("swatch_chip_sel"),
                selected,
                crate::animation::SpringConfig::snappy(),
            );
            let visual_rect = anim.transform_rect(rect);
            let fg = crate::theme_styles::lerp_rgba(
                tokens.text_muted,
                tokens.text,
                sel_t.max(anim.hover_t),
            );
            if ui.is_rect_visible(rect) {
                let p = ui.painter();
                let galley = p.layout_no_wrap(name.to_owned(), font_id, fg);
                let base_fill = crate::theme_styles::lerp_rgba(
                    tokens.bg_input,
                    tokens.bg_surface_hover,
                    anim.hover_t,
                );
                let fill = crate::theme_styles::lerp_rgba(
                    base_fill,
                    blend_color(tokens.bg_surface, swatch, 0.18),
                    sel_t,
                );
                let base_stroke = crate::theme_styles::lerp_rgba(
                    tokens.border,
                    tokens.border_strong,
                    anim.hover_t,
                );
                let stroke_col = crate::theme_styles::lerp_rgba(base_stroke, swatch, sel_t);
                if style.refraction_border {
                    if selected || sel_t > 0.35 {
                        crate::theme_styles::paint_tinted_glass_pill(
                            ui.ctx(),
                            p,
                            visual_rect,
                            chip_r,
                            &style,
                            tokens,
                            fill,
                            (0.65 + 0.25 * anim.hover_t).min(1.0),
                        );
                    } else {
                        crate::theme_styles::paint_glass_surface_overlay(
                            ui.ctx(),
                            p,
                            visual_rect,
                            chip_r,
                            &style,
                            tokens,
                            0.20 + 0.52 * anim.hover_t,
                            true,
                        );
                    }
                } else {
                    p.rect_filled(visual_rect, chip_r, fill);
                    p.rect_stroke(
                        visual_rect,
                        chip_r,
                        Stroke::new(1.0_f32 + 0.5 * sel_t, stroke_col),
                        StrokeKind::Inside,
                    );
                }
                let dot_rect = egui::Rect::from_center_size(
                    Pos2::new(visual_rect.left() + 14.0, visual_rect.center().y),
                    Vec2::splat(12.0),
                );
                let dot_r = if style.refraction_border {
                    CornerRadius::same(6)
                } else {
                    CornerRadius::same(3)
                };
                p.rect_filled(dot_rect, dot_r, swatch);
                p.galley(
                    Pos2::new(
                        dot_rect.right() + 6.0,
                        visual_rect.center().y - galley.size().y * 0.5,
                    ),
                    galley,
                    fg,
                );
            }
            resp.clicked()
        }

        let mut style_dirty = false;
        let mut should_save = false;

        let live_tokens = Tokens::from_config(&state.config.theme);
        let live_style = ThemeStyleParams::from_config(&state.config.theme);
        if state.config.theme.preset == ThemePreset::LiquidGlass {
            let is_bright_bg = state.config.theme.liquid_glass.backdrop.is_bright();
            let header_fg = Color32::from_rgb(0xF4, 0xF4, 0xF1);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 6.0);
                let title_galley = ui.painter().layout_no_wrap(
                    "Живое превью".to_owned(),
                    egui::FontId::proportional(14.0),
                    header_fg,
                );
                let (title_rect, _) = ui.allocate_exact_size(
                    title_galley.size() + Vec2::new(18.0, 8.0),
                    egui::Sense::hover(),
                );
                paint_caption_backdrop(
                    ui.painter(),
                    egui::Rect::from_center_size(title_rect.center(), title_galley.size()),
                    is_bright_bg,
                );
                ui.painter().galley(
                    Pos2::new(
                        title_rect.center().x - title_galley.size().x * 0.5,
                        title_rect.center().y - title_galley.size().y * 0.5,
                    ),
                    title_galley,
                    header_fg,
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.push_id("lg_compare_mode_seg", |ui| {
                        let compare_opts = [
                            SegmentedOption::new(GlassCompareMode::Glass, "Стекло"),
                            SegmentedOption::new(GlassCompareMode::Split, "Сравнение"),
                            SegmentedOption::new(GlassCompareMode::Blur, "CSS Blur"),
                        ];
                        let _ = segmented_switch(
                            ui,
                            &live_tokens,
                            &mut self.glass_compare_mode,
                            &compare_opts,
                        );
                    });
                });
            });
            ui.add_space(6.0);

            let stage_w = ui.available_width().max(260.0);
            let row2_two_lines = stage_w < 820.0;
            let stage_h = if row2_two_lines { 222.0 } else { 176.0 };
            let (preview_rect, _) =
                ui.allocate_exact_size(Vec2::new(stage_w, stage_h), egui::Sense::hover());

            let split_x_opt = match self.glass_compare_mode {
                GlassCompareMode::Glass => None,
                GlassCompareMode::Blur => Some(f32::INFINITY),
                GlassCompareMode::Split => {
                    let frac = self.glass_split_frac.clamp(0.05, 0.95);
                    Some(preview_rect.left() + preview_rect.width() * frac)
                }
            };

            if let Some(sx) = split_x_opt {
                push_split_compare_x(ui.ctx(), sx);
            }

            let mut stage_ui = ui.new_child(
                egui::UiBuilder::new().max_rect(preview_rect.shrink2(Vec2::new(8.0, 6.0))),
            );
            {
                let cx = stage_ui.max_rect().center().x;
                let pill_rect = egui::Rect::from_center_size(
                    Pos2::new(cx, preview_rect.top() + 67.0),
                    Vec2::new(156.0, 54.0),
                );
                let pill_resp = stage_ui.interact(
                    pill_rect,
                    ui.make_persistent_id("lg_showcase_thick_pill"),
                    egui::Sense::click(),
                );
                if pill_resp.hovered() {
                    stage_ui
                        .ctx()
                        .set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let thick_tint = if is_bright_bg {
                    Color32::from_rgba_unmultiplied(12, 16, 20, 26)
                } else {
                    Color32::TRANSPARENT
                };
                paint_thick_glass_slab(
                    stage_ui.ctx(),
                    stage_ui.painter(),
                    pill_rect,
                    CornerRadius::same(27),
                    &live_style,
                    thick_tint,
                    1.35,
                    24.0,
                    pill_resp.id,
                    true,
                );

                let cap_text = "3D Thick Glass — наведи и нажми";
                let cap_galley = stage_ui.painter().layout_no_wrap(
                    cap_text.to_owned(),
                    egui::FontId::proportional(11.5),
                    header_fg,
                );
                let cap_rect = egui::Rect::from_center_size(
                    Pos2::new(cx, pill_rect.bottom() + 14.0),
                    cap_galley.size(),
                );
                paint_caption_backdrop(stage_ui.painter(), cap_rect, is_bright_bg);
                stage_ui
                    .painter()
                    .galley(cap_rect.min, cap_galley, header_fg);

                let controls_top = preview_rect.top() + 124.0;
                let controls_area = egui::Rect::from_min_max(
                    Pos2::new(stage_ui.max_rect().left(), controls_top),
                    Pos2::new(stage_ui.max_rect().right(), preview_rect.bottom() - 6.0),
                );
                let mut row_ui = stage_ui.new_child(egui::UiBuilder::new().max_rect(controls_area));
                row_ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);

                    let draw_showcase_pill =
                        |ui: &mut Ui,
                         id_key: &str,
                         label: &str,
                         tint: Color32,
                         frost_lod: f32,
                         fg: Color32| {
                            let font = egui::FontId::proportional(12.5);
                            let tw = ui
                                .painter()
                                .layout_no_wrap(label.to_owned(), font.clone(), fg)
                                .size()
                                .x;
                            let (r, resp) = ui.allocate_exact_size(
                                Vec2::new((tw + 32.0).max(74.0), 36.0),
                                egui::Sense::click(),
                            );
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let anim = crate::animation::animate_interaction(
                                ui.ctx(),
                                ui.make_persistent_id(id_key),
                                resp.hovered(),
                                resp.is_pointer_button_down_on(),
                            );
                            let vis = anim.transform_rect(r);
                            paint_glass_panel_ex(
                                ui.ctx(),
                                ui.painter(),
                                vis,
                                CornerRadius::same(18),
                                &live_style,
                                tint,
                                22.0,
                                20.0,
                                frost_lod,
                                anim.hover_t,
                                true,
                            );
                            ui.painter().text(
                                vis.center(),
                                egui::Align2::CENTER_CENTER,
                                label,
                                font,
                                fg,
                            );
                        };

                    let clear_tint = if is_bright_bg {
                        Color32::from_rgba_unmultiplied(8, 10, 12, 56)
                    } else {
                        Color32::TRANSPARENT
                    };
                    let frost_tint = if is_bright_bg {
                        Color32::from_rgba_unmultiplied(12, 14, 24, 96)
                    } else {
                        Color32::from_rgba_unmultiplied(12, 14, 24, 48)
                    };
                    draw_showcase_pill(ui, "lg_show_clear", "Clear", clear_tint, 0.0, header_fg);
                    draw_showcase_pill(ui, "lg_show_frost", "Frost", frost_tint, 2.6, header_fg);
                    draw_showcase_pill(
                        ui,
                        "lg_show_tinted",
                        "Tinted",
                        Color32::from_rgba_unmultiplied(255, 104, 46, 115),
                        0.0,
                        Color32::from_rgb(0xFF, 0xFE, 0xFA),
                    );

                    let (icon_rect, icon_resp) =
                        ui.allocate_exact_size(Vec2::splat(38.0), egui::Sense::click());
                    if icon_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    let icon_anim = crate::animation::animate_interaction(
                        ui.ctx(),
                        ui.make_persistent_id("lg_show_round_icon"),
                        icon_resp.hovered(),
                        icon_resp.is_pointer_button_down_on(),
                    );
                    let icon_vis = icon_anim.transform_rect(icon_rect);
                    paint_glass_panel_ex(
                        ui.ctx(),
                        ui.painter(),
                        icon_vis,
                        CornerRadius::same(19),
                        &live_style,
                        clear_tint,
                        19.0,
                        19.0,
                        0.0,
                        icon_anim.hover_t,
                        true,
                    );
                    paint_vector_icon(
                        ui.painter(),
                        egui::Rect::from_center_size(icon_vis.center(), Vec2::splat(16.0)),
                        VectorIcon::Settings,
                        header_fg,
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(56.0, 36.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            let _ = smooth_toggle(ui, &mut self.preview_toggle);
                        },
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(200.0, 36.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            let _ = liquid_glass_slider(
                                ui,
                                "lg_preview_slider",
                                &mut self.preview_slider,
                                0.0..=100.0,
                                0,
                                "%",
                                &live_tokens,
                                &live_style,
                                140.0,
                            );
                        },
                    );

                    ui.allocate_ui_with_layout(
                        Vec2::new(200.0, 36.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.push_id("lg_preview_demo_seg", |ui| {
                                let demo_opts = [
                                    SegmentedOption::new(0u8, "Дом"),
                                    SegmentedOption::new(1u8, "Игры"),
                                    SegmentedOption::new(2u8, "Опции"),
                                ];
                                let _ = segmented_switch(
                                    ui,
                                    &live_tokens,
                                    &mut self.preview_seg,
                                    &demo_opts,
                                );
                            });
                        },
                    );
                });
            }

            if split_x_opt.is_some() {
                pop_split_compare_x(ui.ctx());
            }

            if self.glass_compare_mode == GlassCompareMode::Split {
                let frac = self.glass_split_frac.clamp(0.05, 0.95);
                let split_x = preview_rect.left() + preview_rect.width() * frac;
                let knob_center = Pos2::new(split_x, preview_rect.top() + 18.0);
                let knob_rect = egui::Rect::from_center_size(knob_center, Vec2::splat(36.0));
                let divider_hit = egui::Rect::from_min_max(
                    Pos2::new(split_x - 14.0, preview_rect.top()),
                    Pos2::new(split_x + 14.0, preview_rect.bottom()),
                );

                let divider_resp = ui.interact(
                    divider_hit,
                    ui.make_persistent_id("lg_split_divider_drag"),
                    egui::Sense::drag(),
                );
                let knob_resp = ui.interact(
                    knob_rect,
                    ui.make_persistent_id("lg_split_knob_drag"),
                    egui::Sense::click_and_drag(),
                );

                if divider_resp.dragged() || knob_resp.dragged() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    let pos_opt = knob_resp
                        .interact_pointer_pos()
                        .or_else(|| divider_resp.interact_pointer_pos());
                    if let Some(pos) = pos_opt {
                        self.glass_split_frac = ((pos.x - preview_rect.left())
                            / preview_rect.width().max(1.0))
                        .clamp(0.05, 0.95);
                    }
                } else if knob_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                } else if divider_resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }

                let split_x = preview_rect.left()
                    + preview_rect.width() * self.glass_split_frac.clamp(0.05, 0.95);
                let knob_rect = egui::Rect::from_center_size(
                    Pos2::new(split_x, preview_rect.top() + 18.0),
                    Vec2::splat(36.0),
                );
                let p = ui.painter();
                p.line_segment(
                    [
                        Pos2::new(split_x, preview_rect.top()),
                        Pos2::new(split_x, preview_rect.bottom()),
                    ],
                    Stroke::new(5.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
                );
                p.line_segment(
                    [
                        Pos2::new(split_x, preview_rect.top()),
                        Pos2::new(split_x, preview_rect.bottom()),
                    ],
                    Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 224)),
                );

                let draw_compare_badge = |label: &str, right_aligned: bool| {
                    let font = egui::FontId::proportional(10.5);
                    let galley = p.layout_no_wrap(label.to_owned(), font, header_fg);
                    let bw = galley.size().x + 16.0;
                    let bh = 20.0;
                    let bx = if right_aligned {
                        (split_x - 24.0 - bw).max(preview_rect.left() + 4.0)
                    } else {
                        (split_x + 24.0).min(preview_rect.right() - bw - 4.0)
                    };
                    let brect = egui::Rect::from_min_size(
                        Pos2::new(bx, preview_rect.top() + 8.0),
                        Vec2::new(bw, bh),
                    );
                    paint_glass_panel_ex(
                        ui.ctx(),
                        p,
                        brect,
                        CornerRadius::same(10),
                        &live_style,
                        Color32::from_rgba_unmultiplied(10, 12, 16, 138),
                        10.0,
                        10.0,
                        1.4,
                        0.0,
                        false,
                    );
                    p.galley(
                        Pos2::new(
                            brect.center().x - galley.size().x * 0.5,
                            brect.center().y - galley.size().y * 0.5,
                        ),
                        galley,
                        header_fg,
                    );
                };
                draw_compare_badge("CSS BLUR", true);
                draw_compare_badge("REAL GLASS", false);

                paint_glass_lens(
                    ui.ctx(),
                    p,
                    knob_rect,
                    CornerRadius::same(18),
                    &live_style,
                    Color32::TRANSPARENT,
                    20.0,
                    22.0,
                    0.75,
                );
                let kc = knob_rect.center();
                let grip_col = Color32::from_rgba_unmultiplied(255, 255, 255, 210);
                p.line_segment(
                    [
                        Pos2::new(kc.x - 4.0, kc.y - 4.0),
                        Pos2::new(kc.x - 8.0, kc.y),
                    ],
                    Stroke::new(1.5_f32, grip_col),
                );
                p.line_segment(
                    [
                        Pos2::new(kc.x - 8.0, kc.y),
                        Pos2::new(kc.x - 4.0, kc.y + 4.0),
                    ],
                    Stroke::new(1.5_f32, grip_col),
                );
                p.line_segment(
                    [
                        Pos2::new(kc.x + 4.0, kc.y - 4.0),
                        Pos2::new(kc.x + 8.0, kc.y),
                    ],
                    Stroke::new(1.5_f32, grip_col),
                );
                p.line_segment(
                    [
                        Pos2::new(kc.x + 8.0, kc.y),
                        Pos2::new(kc.x + 4.0, kc.y + 4.0),
                    ],
                    Stroke::new(1.5_f32, grip_col),
                );
            }

            ui.add_space(12.0);
        }

        // Card 1: Theme Preset & Accent Palette
        show_themed_card(
            ui,
            card,
            card_r,
            ui.make_persistent_id("settings_custom_theme_card"),
            &style,
            &tokens,
            |ui| {
                ui.set_width(ui.available_width());

                ui.label(
                    RichText::new("1. Тема и акцентный цвет")
                        .color(tokens.text)
                        .strong()
                        .size(14.0),
                );
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Тема оформления:").color(tokens.text));
                    let combo_resp = egui::ComboBox::from_id_salt("settings_theme_preset_combo")
                        .selected_text(state.config.theme.preset.label())
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            for preset in ThemePreset::ALL {
                                if ui
                                    .selectable_label(
                                        state.config.theme.preset == preset,
                                        preset.label(),
                                    )
                                    .clicked()
                                {
                                    state.config.theme.apply_preset(preset);
                                    style_dirty = true;
                                    should_save = true;
                                }
                            }
                        })
                        .response;
                    register_widget(
                        ui,
                        &combo_resp,
                        ElementMeta::new(ElementKind::Select)
                            .label("Тема оформления")
                            .text(state.config.theme.preset.label())
                            .fg(tokens.text)
                            .bg(tokens.bg_input),
                    );
                });
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for preset in ThemePreset::ALL {
                        let is_active = state.config.theme.preset == preset;
                        if choice_chip(ui, &tokens, is_active, preset.label()) {
                            state.config.theme.apply_preset(preset);
                            style_dirty = true;
                            should_save = true;
                        }
                    }
                });

                let preset_hint = match state.config.theme.preset {
                    ThemePreset::LiquidGlass => Some(
                        "Режим Liquid Glass: реальное оптическое преломление, дисперсия и фаска поверх процедурных фонов или прозрачного режима композитора ОС. Своё фото можно выбрать в разделе 2.",
                    ),
                    ThemePreset::Translucent => Some(
                        "Режим Полупрозрачная: чистая тонировка и прозрачность окна на уровне композитора без лишних эффектов.",
                    ),
                    _ => None,
                };
                if let Some(hint) = preset_hint {
                    ui.add_space(4.0);
                    ui.label(RichText::new(hint).color(tokens.text_muted).small());
                }

                ui.add_space(8.0);
                ui.label(
                    RichText::new("Спокойные акценты:")
                        .color(tokens.text_muted)
                        .small(),
                );
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for swatch in CALM_ACCENT_PRESETS {
                        let is_sel = state.config.theme.accent_primary == swatch.primary;
                        if accent_swatch_chip(ui, &tokens, swatch.name, swatch.primary, is_sel) {
                            state.config.theme.accent_primary = swatch.primary;
                            state.config.theme.accent_secondary = swatch.secondary;
                            state.config.theme.status_success = swatch.primary;
                            style_dirty = true;
                            should_save = true;
                        }
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Свой цвет акцента:").color(tokens.text));
                    if ui
                        .color_edit_button_srgb(&mut state.config.theme.accent_primary)
                        .changed()
                    {
                        let pri = state.config.theme.accent_primary;
                        let sec = blend_color(
                            rgb_to_c32(pri),
                            Color32::BLACK,
                            if tokens.is_light() { 0.18 } else { 0.14 },
                        );
                        state.config.theme.accent_secondary = [sec.r(), sec.g(), sec.b()];
                        state.config.theme.status_success = pri;
                        style_dirty = true;
                        should_save = true;
                    }
                });
            },
        );

        ui.add_space(12.0);

        // Card 2: Background Style & Custom Backdrop
        show_themed_card(
            ui,
            card,
            card_r,
            ui.make_persistent_id("settings_custom_bg_card"),
            &style,
            &tokens,
            |ui| {
                ui.set_width(ui.available_width());

                ui.label(
                    RichText::new("2. Фон лаунчера")
                        .color(tokens.text)
                        .strong()
                        .size(14.0),
                );
                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for mode in BackgroundStyle::ALL {
                        let is_sel = state.config.theme.background_style == mode;
                        if choice_chip(ui, &tokens, is_sel, mode.label()) {
                            state.config.theme.background_style = mode;
                            should_save = true;
                        }
                    }
                });

                if state.config.theme.preset == ThemePreset::LiquidGlass {
                    let bg_hint = match state.config.theme.background_style {
                        BackgroundStyle::Procedural
                            if state.config.theme.liquid_glass.backdrop
                                == mq_core::LiquidGlassBackdrop::Transparent =>
                        {
                            "Прозрачный режим композитора ОС без фонового шейдера — сквозь стекло виден рабочий стол."
                        }
                        BackgroundStyle::Procedural => {
                            "Процедурные фоны с реальным оптическим преломлением, дисперсией и 3D-толщиной стекла."
                        }
                        BackgroundStyle::Solid => {
                            "Прозрачный режим композитора ОС с лёгкой стеклянной вуалью поверх окна."
                        }
                        BackgroundStyle::CustomImage => {
                            "Пользовательское фото с оптическим преломлением и размытием на фасках карточек."
                        }
                    };
                    ui.add_space(4.0);
                    ui.label(RichText::new(bg_hint).color(tokens.text_muted).small());

                    if state.config.theme.background_style == BackgroundStyle::Procedural {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Подложка Liquid Glass:")
                                .color(tokens.text_muted)
                                .small(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                            for backdrop in mq_core::LiquidGlassBackdrop::ALL {
                                let is_sel = state.config.theme.liquid_glass.backdrop == backdrop;
                                if choice_chip(ui, &tokens, is_sel, backdrop.label()) {
                                    state.config.theme.liquid_glass.backdrop = backdrop;
                                    style_dirty = true;
                                    should_save = true;
                                }
                            }
                        });

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.label(RichText::new("Анимация фона:").color(tokens.text));
                            if smooth_toggle(
                                ui,
                                &mut state.config.theme.liquid_glass.animate_backdrop,
                            )
                            .changed()
                            {
                                style_dirty = true;
                                should_save = true;
                            }
                        });
                    }
                }

                if state.config.theme.background_style == BackgroundStyle::CustomImage {
                    ui.add_space(6.0);
                    let mut bg_path = state.config.theme.backdrop_path.clone().unwrap_or_default();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Изображение:").color(tokens.text));
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut bg_path)
                                    .hint_text("Путь к .png / .jpg / .webp")
                                    .desired_width(
                                        (ui.available_width() - 80.0).clamp(90.0, 600.0),
                                    ),
                            )
                            .changed()
                        {
                            let cleaned = crate::opener::clean_user_path(&bg_path);
                            state.config.theme.backdrop_path = if cleaned.is_empty() {
                                None
                            } else {
                                Some(cleaned)
                            };
                            should_save = true;
                        }
                        if state.config.theme.backdrop_path.is_some()
                            && secondary_glass_button(ui, None, "Очистить").clicked()
                        {
                            state.config.theme.backdrop_path = None;
                            should_save = true;
                        }
                    });

                    let dim_resp = ui.horizontal(|ui| {
                        ui.label(RichText::new("Затемнение подложки:").color(tokens.text));
                        ui.add(
                            egui::Slider::new(&mut state.config.theme.backdrop_dim, 0.0..=0.90)
                                .step_by(0.05),
                        )
                    });
                    if dim_resp.inner.drag_stopped() {
                        should_save = true;
                    }
                }
            },
        );

        ui.add_space(12.0);

        // Card 3: Live Preview (Liquid Glass showcase is pinned above Card 1)
        if state.config.theme.preset == ThemePreset::LiquidGlass {
            // Optics Card (Liquid Glass only)
            let optics_r = live_style.card_corner_radius(state.config.theme.corner_radius);
            let optics_card = solid_card_frame_with_config(&live_tokens, &state.config.theme)
                .inner_margin(egui::Margin::same(16));
            show_themed_card(
                ui,
                optics_card,
                optics_r,
                ui.make_persistent_id("settings_liquid_glass_optics_card"),
                &live_style,
                &live_tokens,
                |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Оптика Liquid Glass")
                                .color(live_tokens.text)
                                .strong()
                                .size(14.0),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if secondary_glass_button(
                                ui,
                                Some(VectorIcon::Refresh),
                                "Сбросить оптику",
                            )
                            .clicked()
                            {
                                state.config.theme.liquid_glass =
                                    mq_core::LiquidGlassConfig::default();
                                style_dirty = true;
                                should_save = true;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(
                            "Глобальные параметры преломления, фаски, дисперсии, матовости, блика и теней.",
                        )
                        .color(live_tokens.text_muted)
                        .small(),
                    );
                    ui.add_space(10.0);

                    let opt_slider_w = (ui.available_width() - 250.0).clamp(90.0, 280.0);
                    egui::Grid::new("liquid_glass_optics_grid")
                        .num_columns(2)
                        .spacing(Vec2::new(20.0, 10.0))
                        .show(ui, |ui| {
                            let mut optics_row = |label: &str,
                                                  id_key: &str,
                                                  val: &mut f32,
                                                  range: std::ops::RangeInclusive<f32>| {
                                ui.label(RichText::new(label).color(live_tokens.text));
                                let r = liquid_glass_slider(
                                    ui,
                                    id_key,
                                    val,
                                    range,
                                    2,
                                    "",
                                    &live_tokens,
                                    &live_style,
                                    opt_slider_w,
                                );
                                if r.changed() {
                                    style_dirty = true;
                                }
                                if r.drag_stopped() || r.clicked() || (r.changed() && !r.dragged()) {
                                    should_save = true;
                                }
                                ui.end_row();
                            };

                            optics_row(
                                "Преломление:",
                                "lg_opt_refract",
                                &mut state.config.theme.liquid_glass.refract,
                                0.0..=3.0,
                            );
                            optics_row(
                                "Фаска:",
                                "lg_opt_bezel",
                                &mut state.config.theme.liquid_glass.bezel,
                                0.3..=2.5,
                            );
                            optics_row(
                                "Дисперсия:",
                                "lg_opt_dispersion",
                                &mut state.config.theme.liquid_glass.dispersion,
                                0.0..=0.50,
                            );
                            optics_row(
                                "Матовость:",
                                "lg_opt_frost",
                                &mut state.config.theme.liquid_glass.frost,
                                0.0..=3.5,
                            );
                            optics_row(
                                "Блик:",
                                "lg_opt_specular",
                                &mut state.config.theme.liquid_glass.specular,
                                0.0..=2.0,
                            );
                            optics_row(
                                "Тень:",
                                "lg_opt_shadow",
                                &mut state.config.theme.liquid_glass.shadow,
                                0.0..=0.80,
                            );
                        });
                },
            );
        } else {
            let preview_r = live_style.card_corner_radius(state.config.theme.corner_radius);
            let preview_card = solid_card_frame_with_config(&live_tokens, &state.config.theme)
                .inner_margin(egui::Margin::same(14));

            show_themed_card(
                ui,
                preview_card,
                preview_r,
                ui.make_persistent_id("settings_live_preview_glass"),
                &live_style,
                &live_tokens,
                |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("Живое превью")
                            .color(live_tokens.text)
                            .strong()
                            .size(13.0),
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        let pri_col = rgb_to_c32(state.config.theme.accent_primary);
                        let sec_col = rgb_to_c32(state.config.theme.accent_secondary);
                        let _ =
                            accent_button(ui, Some(VectorIcon::Play), "Основная кнопка", pri_col);
                        let _ = secondary_glass_button(ui, Some(VectorIcon::Folder), "Вторичная");
                        tag_pill(ui, "Fabric", sec_col);
                        let mut sample_toggle = true;
                        let _ = smooth_toggle(ui, &mut sample_toggle);
                    });
                },
            );
        }

        ui.add_space(12.0);

        // Card 4: Surfaces, Radius, Density & Scale + Export
        show_themed_card(
            ui,
            card,
            card_r,
            ui.make_persistent_id("settings_custom_sliders_card"),
            &style,
            &tokens,
            |ui| {
                ui.set_width(ui.available_width());

                ui.label(
                    RichText::new("3. Карточки, скругления и масштаб")
                        .color(tokens.text)
                        .strong()
                        .size(14.0),
                );
                ui.add_space(6.0);

                egui::Grid::new("customization_sliders_grid")
                    .num_columns(2)
                    .spacing(Vec2::new(20.0, 8.0))
                    .show(ui, |ui| {
                        let mut slider_row = |label: &str, slider: egui::Slider<'_>| {
                            ui.label(RichText::new(label).color(tokens.text));
                            ui.scope(|ui| {
                                ui.spacing_mut().slider_width = 210.0;
                                let r = ui.add(slider);
                                if r.changed() {
                                    style_dirty = true;
                                }
                                if r.drag_stopped() {
                                    should_save = true;
                                }
                            });
                            ui.end_row();
                        };

                        slider_row(
                            "Прозрачность окна:",
                            egui::Slider::new(&mut state.config.theme.window_opacity, 0.35..=1.00)
                                .step_by(0.01),
                        );
                        slider_row(
                            "Прозрачность карточек:",
                            egui::Slider::new(&mut state.config.theme.card_opacity, 0.10..=1.00)
                                .step_by(0.01),
                        );
                        slider_row(
                            "Акцентная обводка карточек:",
                            egui::Slider::new(&mut state.config.theme.border_glow, 0.00..=1.00)
                                .step_by(0.05),
                        );
                        slider_row(
                            "Скругление углов:",
                            egui::Slider::new(&mut state.config.theme.corner_radius, 0.0..=32.0)
                                .step_by(1.0)
                                .suffix(" px"),
                        );
                        slider_row(
                            "Масштаб интерфейса:",
                            egui::Slider::new(&mut state.config.theme.ui_scale, 0.80..=1.50)
                                .step_by(0.05),
                        );
                        slider_row(
                            "Размер шрифта:",
                            egui::Slider::new(&mut state.config.theme.font_size, 12.0..=18.0)
                                .step_by(0.5)
                                .suffix(" px"),
                        );
                    });

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    ui.label(RichText::new("Плотность:").color(tokens.text));
                    for (density, label) in [
                        (UiDensity::Compact, "Компактная"),
                        (UiDensity::Comfortable, "Комфортная"),
                        (UiDensity::Spacious, "Просторная"),
                    ] {
                        if choice_chip(ui, &tokens, state.config.theme.density == density, label) {
                            state.config.theme.density = density;
                            style_dirty = true;
                            should_save = true;
                        }
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);

                egui::CollapsingHeader::new(
                    RichText::new("Тонкая настройка цветов и экспорт").color(tokens.text),
                )
                .default_open(false)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Фон окна:").color(tokens.text));
                        if ui
                            .color_edit_button_srgb(&mut state.config.theme.bg_window)
                            .changed()
                        {
                            state.config.theme.preset = ThemePreset::Custom;
                            style_dirty = true;
                            should_save = true;
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new("Фон карточек:").color(tokens.text));
                        if ui
                            .color_edit_button_srgb(&mut state.config.theme.bg_card)
                            .changed()
                        {
                            state.config.theme.preset = ThemePreset::Custom;
                            style_dirty = true;
                            should_save = true;
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new("Текст:").color(tokens.text));
                        if ui
                            .color_edit_button_srgb(&mut state.config.theme.text_primary)
                            .changed()
                        {
                            state.config.theme.preset = ThemePreset::Custom;
                            style_dirty = true;
                            should_save = true;
                        }
                        ui.add_space(8.0);
                        ui.label(RichText::new("Приглушённый:").color(tokens.text));
                        if ui
                            .color_edit_button_srgb(&mut state.config.theme.text_muted)
                            .changed()
                        {
                            state.config.theme.preset = ThemePreset::Custom;
                            style_dirty = true;
                            should_save = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Файл темы:").color(tokens.text));
                        ui.text_edit_singleline(&mut self.theme_export_path);
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if secondary_glass_button(
                            ui,
                            Some(VectorIcon::Download),
                            "Экспортировать тему в файл",
                        )
                        .clicked()
                        {
                            let cleaned = crate::opener::clean_user_path(&self.theme_export_path);
                            let target_path = if cleaned.is_empty() {
                                state.paths.theme_file()
                            } else {
                                std::path::PathBuf::from(cleaned)
                            };
                            match state.config.theme.save_to_file(&target_path) {
                                Ok(()) => {
                                    state.status_message = Some((
                                        format!(
                                            "Тема успешно экспортирована в {}",
                                            target_path.display()
                                        ),
                                        false,
                                    ));
                                }
                                Err(e) => {
                                    state.status_message = Some((
                                        format!(
                                            "Не удалось экспортировать тему в {}: {e}",
                                            target_path.display()
                                        ),
                                        true,
                                    ));
                                }
                            }
                        }

                        if secondary_glass_button(
                            ui,
                            Some(VectorIcon::Folder),
                            "Импортировать тему из файла",
                        )
                        .clicked()
                        {
                            let cleaned = crate::opener::clean_user_path(&self.theme_export_path);
                            let target_path = if cleaned.is_empty() {
                                state.paths.theme_file()
                            } else {
                                std::path::PathBuf::from(cleaned)
                            };
                            if let Ok(loaded) = ThemeConfig::load_from_file(&target_path) {
                                state.config.theme = loaded;
                                apply_theme(ui.ctx(), &state.config.theme);
                                let _ = state.config.save(&state.paths);
                                state.status_message = Some((
                                    format!("Тема успешно загружена из {}", target_path.display()),
                                    false,
                                ));
                            } else {
                                state.status_message = Some((
                                    format!(
                                        "Не удалось прочитать файл темы {}",
                                        target_path.display()
                                    ),
                                    true,
                                ));
                            }
                        }
                    });
                });
            },
        );

        if style_dirty {
            apply_theme(ui.ctx(), &state.config.theme);
        }
        if should_save {
            let _ = state.config.save(&state.paths);
        }
    }

    fn render_launch_settings(&mut self, ui: &mut Ui, state: &mut UiState) {
        let tokens = Tokens::from_config(&state.config.theme);
        let style = ThemeStyleParams::from_config(&state.config.theme);
        let card_r = style.card_corner_radius(state.config.theme.corner_radius);
        let card = solid_card_frame_with_config(&tokens, &state.config.theme)
            .inner_margin(egui::Margin::same(14));

        show_themed_card(
            ui,
            card,
            card_r,
            ui.make_persistent_id("settings_launch_glass"),
            &style,
            &tokens,
            |ui| {
                ui.set_width(ui.available_width());

                // 1. RAM Allocation
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Выделение оперативной памяти (JVM RAM)")
                            .strong()
                            .size(14.0),
                    );
                    if secondary_glass_button(
                        ui,
                        Some(VectorIcon::Cpu),
                        "Оптимизировать под мой ПК",
                    )
                    .clicked()
                    {
                        let total_ram = mq_core::total_memory_mb();
                        let rec = mq_launch::recommend_jvm_tuning(total_ram, 21, 0);
                        state.config.default_memory_min_mb = rec.memory_min_mb;
                        state.config.default_memory_max_mb = rec.memory_max_mb;
                        state.config.default_jvm_args = rec.jvm_args;
                        state.status_message = Some((rec.summary_ru.clone(), false));
                        if let Err(e) = state.config.save(&state.paths) {
                            state.status_message =
                                Some((format!("Ошибка сохранения настроек: {e}"), true));
                        }
                    }
                });
                ui.add_space(4.0);
                let changed_min = ui
                    .horizontal_wrapped(|ui| {
                        ui.label("Минимум RAM (-Xms):");
                        ui.add(
                            egui::Slider::new(&mut state.config.default_memory_min_mb, 512..=8192)
                                .suffix(" MB")
                                .step_by(256.0),
                        )
                        .changed()
                    })
                    .inner;
                let changed_max = ui
                    .horizontal_wrapped(|ui| {
                        ui.label("Максимум RAM (-Xmx):");
                        ui.add(
                            egui::Slider::new(
                                &mut state.config.default_memory_max_mb,
                                1024..=32768,
                            )
                            .suffix(" MB")
                            .step_by(512.0),
                        )
                        .changed()
                    })
                    .inner;
                reconcile_ram(
                    &mut state.config.default_memory_min_mb,
                    &mut state.config.default_memory_max_mb,
                    changed_min && !changed_max,
                );
                ui.label(
                    RichText::new("Минимум не может превышать максимум.")
                        .small()
                        .color(tokens.text_muted),
                );

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(10.0);

                // 2. Quick JVM Flag Presets
                ui.label(
                    RichText::new("Быстрые пресеты аргументов JVM")
                        .strong()
                        .size(14.0),
                );
                ui.add_space(4.0);

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    if secondary_glass_button(
                        ui,
                        Some(VectorIcon::Cpu),
                        "Aikar's Flags (High Perf)",
                    )
                    .clicked()
                    {
                        state.config.default_jvm_args = vec![
                            "-XX:+UseG1GC".to_string(),
                            "-XX:+ParallelRefProcEnabled".to_string(),
                            "-XX:MaxGCPauseMillis=200".to_string(),
                            "-XX:+UnlockExperimentalVMOptions".to_string(),
                            "-XX:+DisableExplicitGC".to_string(),
                            "-XX:+AlwaysPreTouch".to_string(),
                            "-XX:G1NewSizePercent=30".to_string(),
                            "-XX:G1MaxNewSizePercent=40".to_string(),
                            "-XX:G1ReservePercent=20".to_string(),
                            "-XX:G1HeapWastePercent=5".to_string(),
                            "-XX:G1MixedGCCountTarget=4".to_string(),
                            "-XX:InitiatingHeapOccupancyPercent=15".to_string(),
                            "-XX:G1MixedGCLiveThresholdPercent=90".to_string(),
                            "-XX:G1RSetUpdatingPauseTimePercent=5".to_string(),
                            "-XX:SurvivorRatio=32".to_string(),
                            "-XX:+PerfDisableSharedMem".to_string(),
                            "-XX:MaxTenuringThreshold=1".to_string(),
                        ];
                    }

                    if secondary_glass_button(ui, Some(VectorIcon::Cpu), "Java 21 Generational ZGC")
                        .clicked()
                    {
                        state.config.default_jvm_args = vec![
                            "-XX:+UnlockExperimentalVMOptions".to_string(),
                            "-XX:+UseZGC".to_string(),
                            "-XX:+ZGenerational".to_string(),
                        ];
                    }

                    if secondary_glass_button(ui, Some(VectorIcon::Cpu), "Low-End PC (Low Memory)")
                        .clicked()
                    {
                        state.config.default_jvm_args = vec![
                            "-XX:+UseG1GC".to_string(),
                            "-XX:+ParallelRefProcEnabled".to_string(),
                            "-XX:MaxGCPauseMillis=100".to_string(),
                            "-XX:+UnlockExperimentalVMOptions".to_string(),
                            "-XX:G1NewSizePercent=20".to_string(),
                        ];
                    }
                });

                ui.add_space(8.0);
                egui::CollapsingHeader::new("Расширенные настройки запуска (для опытных)")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label("Текущие аргументы JVM:");
                        let mut jvm_args_str = state.config.default_jvm_args.join(" ");
                        if ui.text_edit_singleline(&mut jvm_args_str).changed() {
                            state.config.default_jvm_args = jvm_args_str
                                .split_whitespace()
                                .map(|s| s.to_string())
                                .collect();
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);

                        // Wrapper Command
                        ui.label(
                            RichText::new("Команда-обёртка запуска игры")
                                .strong()
                                .size(14.0),
                        );
                        ui.add_space(4.0);

                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .selectable_label(state.config.default_wrapper.is_none(), "Без обёртки")
                                .clicked()
                            {
                                state.config.default_wrapper = None;
                            }
                            if cfg!(target_os = "windows") {
                                ui.label(
                                    RichText::new(
                                        "Linux-пресеты (gamemoderun, mangohud, prime-run) скрыты на Windows.",
                                    )
                                    .color(tokens.text_muted)
                                    .small(),
                                );
                            } else {
                                if ui
                                    .selectable_label(
                                        state.config.default_wrapper.as_deref() == Some("gamemoderun"),
                                        "gamemoderun",
                                    )
                                    .clicked()
                                {
                                    state.config.default_wrapper = Some("gamemoderun".to_string());
                                }
                                if ui
                                    .selectable_label(
                                        state.config.default_wrapper.as_deref() == Some("mangohud"),
                                        "mangohud",
                                    )
                                    .clicked()
                                {
                                    state.config.default_wrapper = Some("mangohud".to_string());
                                }
                                if ui
                                    .selectable_label(
                                        state.config.default_wrapper.as_deref() == Some("prime-run"),
                                        "prime-run",
                                    )
                                    .clicked()
                                {
                                    state.config.default_wrapper = Some("prime-run".to_string());
                                }
                            }
                        });

                        let mut custom_wrapper = state.config.default_wrapper.clone().unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.label("Или произвольная команда:");
                            if ui.text_edit_singleline(&mut custom_wrapper).changed() {
                                state.config.default_wrapper = if custom_wrapper.trim().is_empty() {
                                    None
                                } else {
                                    Some(custom_wrapper.trim().to_string())
                                };
                            }
                        });
                    });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(10.0);

                // 4. Action upon Launch
                let is_en = state.config.launcher_locale.starts_with("en");
                ui.label(
                    RichText::new(tr_set(
                        is_en,
                        "Поведение лаунчера при запуске Minecraft",
                        "Launcher Behavior on Minecraft Launch",
                    ))
                    .strong()
                    .size(14.0),
                );
                ui.add_space(4.0);

                ui.horizontal_wrapped(|ui| {
                    let prev_action = state.config.theme.launch_action;
                    ui.selectable_value(
                        &mut state.config.theme.launch_action,
                        LaunchAction::KeepOpen,
                        tr_set(is_en, "Оставить лаунчер открытым", "Keep launcher open"),
                    );
                    ui.selectable_value(
                        &mut state.config.theme.launch_action,
                        LaunchAction::Minimize,
                        tr_set(is_en, "Свернуть", "Minimize"),
                    );
                    ui.selectable_value(
                        &mut state.config.theme.launch_action,
                        LaunchAction::HideUntilExit,
                        tr_set(is_en, "Скрыть до выхода из игры", "Hide until game exits"),
                    );
                    if state.config.theme.launch_action != prev_action {
                        state.config.hide_on_launch =
                            state.config.theme.launch_action != LaunchAction::KeepOpen;
                        let _ = state.config.save(&state.paths);
                    }
                });

                ui.add_space(8.0);

                // Discord Rich Presence
                let mut d_rpc = state.config.discord_rpc_enabled;
                if ui
                    .checkbox(
                        &mut d_rpc,
                        tr_set(
                            is_en,
                            "Discord Rich Presence (отображать статус игры)",
                            "Discord Rich Presence (show game activity)",
                        ),
                    )
                    .changed()
                {
                    state.config.discord_rpc_enabled = d_rpc;
                    state.discord_rpc_dirty = true;
                    let _ = state.config.save(&state.paths);
                }

                // Автобэкап миров перед запуском
                let mut auto_bk = state.config.auto_backup_worlds;
                ui.horizontal(|ui| {
                    if ui
                        .checkbox(
                            &mut auto_bk,
                            tr_set(
                                is_en,
                                "Автобэкап миров перед запуском",
                                "Auto-backup worlds before launch",
                            ),
                        )
                        .changed()
                    {
                        state.config.auto_backup_worlds = auto_bk;
                        let _ = state.config.save(&state.paths);
                    }
                    if state.config.auto_backup_worlds {
                        ui.add_space(12.0);
                        ui.label(tr_set(is_en, "Хранить копий:", "Keep backups:"));
                        let mut max_bk = state.config.max_world_backups.clamp(1, 10);
                        if ui.add(egui::Slider::new(&mut max_bk, 1..=10)).changed() {
                            state.config.max_world_backups = max_bk;
                            let _ = state.config.save(&state.paths);
                        }
                    }
                });

                // Компактный мини-оверлей при запуске
                ui.horizontal(|ui| {
                    let mut mini_ov = state.config.mini_overlay_on_launch;
                    if ui
                        .checkbox(
                            &mut mini_ov,
                            tr_set(
                                is_en,
                                "Компактный мини-оверлей при запуске",
                                "Compact mini-overlay on launch",
                            ),
                        )
                        .changed()
                    {
                        state.config.mini_overlay_on_launch = mini_ov;
                        let _ = state.config.save(&state.paths);
                    }
                    ui.add_space(8.0);
                    let toggle_label = if state.mini_overlay_active {
                        tr_set(is_en, "Отключить мини-оверлей", "Disable mini-overlay")
                    } else {
                        tr_set(is_en, "Переключить мини-оверлей", "Toggle mini-overlay")
                    };
                    if secondary_glass_button(ui, None, toggle_label).clicked() {
                        state.mini_overlay_active = !state.mini_overlay_active;
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(10.0);

                // 5. Java Runtimes & 1-Click Adoptium Downloader
                ui.label(
                    RichText::new("Управление Java (JRE / JDK)")
                        .strong()
                        .size(14.0),
                );
                ui.add_space(4.0);

                let tokens = Tokens::from_config(&state.config.theme);
                if state.discovered_java_runtimes.is_none() && !state.is_discovering_java {
                    state.is_discovering_java = true;
                    let _ = state
                        .cmd_sender
                        .send(crate::state::UiWorkerCommand::DiscoverJavaRuntimes);
                }

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
                    if state.is_discovering_java && state.discovered_java_runtimes.is_none() {
                        ui.label(
                            RichText::new("Поиск установленных версий Java...")
                                .color(tokens.text_muted)
                                .small(),
                        );
                    } else if let Some(ref runtimes) = state.discovered_java_runtimes {
                        if runtimes.is_empty() {
                            ui.label(
                                RichText::new("Установленные версии Java не найдены в системе")
                                    .color(tokens.text_muted),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!("Найдено JVM в системе: {}", runtimes.len()))
                                    .color(tokens.text_muted)
                                    .small(),
                            );
                        }
                    }
                    if !state.is_discovering_java
                        && secondary_glass_button(ui, Some(VectorIcon::Refresh), "Обновить")
                            .clicked()
                    {
                        state.is_discovering_java = true;
                        let _ = state
                            .cmd_sender
                            .send(crate::state::UiWorkerCommand::DiscoverJavaRuntimes);
                    }
                });

                if let Some(ref runtimes) = state.discovered_java_runtimes {
                    for rt in runtimes.iter().take(5) {
                        ui.horizontal(|ui| {
                            version_badge(
                                ui,
                                &format!("Java {}", rt.major_version),
                                crate::theme::ACCENT_COBALT,
                            );
                            ui.label(RichText::new(&rt.vendor).color(tokens.text).strong());
                            ui.label(
                                RichText::new(rt.path.display().to_string())
                                    .color(tokens.text_muted)
                                    .small(),
                            );
                        });
                    }
                }

                ui.add_space(6.0);
                ui.label(tr_set(
                    is_en,
                    "Скачать проверенную Eclipse Temurin JRE напрямую из Adoptium:",
                    "Download verified Eclipse Temurin JRE directly from Adoptium:",
                ));
                if state.is_downloading_java {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(tr_set(
                                is_en,
                                "Скачивание и установка Eclipse Temurin Java...",
                                "Downloading and installing Eclipse Temurin Java...",
                            ))
                            .color(ACCENT_COBALT)
                            .small(),
                        );
                    });
                }
                ui.add_enabled_ui(!state.is_downloading_java, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        for &ver in &[8u32, 17u32, 21u32] {
                            let btn_label = match (ver, is_en) {
                                (8, false) => "Скачать Java 8 (<= 1.16.5)",
                                (8, true) => "Download Java 8 (<= 1.16.5)",
                                (17, false) => "Скачать Java 17 (1.17 - 1.20.4)",
                                (17, true) => "Download Java 17 (1.17 - 1.20.4)",
                                (21, false) => "Скачать Java 21 (1.20.5+)",
                                (21, true) => "Download Java 21 (1.20.5+)",
                                _ => "Download Java",
                            };
                            if secondary_glass_button(ui, Some(VectorIcon::Download), btn_label)
                                .clicked()
                            {
                                state.is_downloading_java = true;
                                let java_dir = state.paths.java_dir();
                                let bus = state.event_bus.clone();
                                let cmd_tx = state.cmd_sender.clone();
                                let resp_tx = state.resp_sender.clone();
                                tokio::spawn(async move {
                                    struct JavaDownloadGuard(
                                        flume::Sender<crate::state::UiWorkerResponse>,
                                    );
                                    impl Drop for JavaDownloadGuard {
                                        fn drop(&mut self) {
                                            let _ = self.0.send(
                                                crate::state::UiWorkerResponse::JavaDownloadFinished,
                                            );
                                        }
                                    }
                                    let _guard = JavaDownloadGuard(resp_tx);
                                    bus.publish(mq_core::Event::PhaseStarted {
                                        phase: format!("Скачивание Eclipse Temurin Java {ver}"),
                                        total_items: 1,
                                    });
                                    let client = reqwest::Client::builder()
                                        .timeout(std::time::Duration::from_secs(120))
                                        .build()
                                        .unwrap_or_default();
                                    match mq_launch::download_adoptium_java(&client, ver, &java_dir)
                                        .await
                                    {
                                        Ok(rt) => {
                                            let _ = cmd_tx.send(
                                                crate::state::UiWorkerCommand::DiscoverJavaRuntimes,
                                            );
                                            bus.publish(mq_core::Event::PhaseCompleted {
                                                phase: format!(
                                                    "Java {ver} успешно установлена: {}",
                                                    rt.full_version
                                                ),
                                                elapsed_ms: 0,
                                            });
                                        }
                                        Err(e) => {
                                            bus.publish(mq_core::Event::TaskError {
                                                context: format!("Загрузка Java {ver}"),
                                                message: e.to_string(),
                                            });
                                        }
                                    }
                                });
                            }
                        }
                    });
                });
            },
        );
    }

    fn render_localization_settings(&mut self, ui: &mut Ui, state: &mut UiState) {
        let tokens = Tokens::from_config(&state.config.theme);
        let style = ThemeStyleParams::from_config(&state.config.theme);
        let card_r = style.card_corner_radius(state.config.theme.corner_radius);
        let card = solid_card_frame_with_config(&tokens, &state.config.theme)
            .inner_margin(egui::Margin::same(14));
        let lang_code = state.config.launcher_locale.clone();
        let is_en = lang_code.starts_with("en");

        show_themed_card(
            ui,
            card,
            card_r,
            ui.make_persistent_id("settings_loc_glass"),
            &style,
            &tokens,
            |ui| {
                ui.set_width(ui.available_width());

                // 1. Launcher Interface Language (supported UI languages only: Russian & English)
                ui.label(
                    RichText::new(format!("1. {}", tr("settings_language", &lang_code)))
                        .color(tokens.text)
                        .strong()
                        .size(14.0),
                );
                ui.add_space(4.0);

                ui.horizontal_wrapped(|ui| {
                    for lang in [Language::Russian, Language::English] {
                        let is_active = if lang == Language::English {
                            state.config.launcher_locale.starts_with("en")
                        } else {
                            !state.config.launcher_locale.starts_with("en")
                        };
                        if ui.selectable_label(is_active, lang.native_name()).clicked() {
                            if locale_follows_launcher(
                                &state.config.launcher_locale,
                                &state.config.default_mc_locale,
                            ) {
                                state.config.default_mc_locale =
                                    mq_meta::launcher_locale_to_mc_locale(lang.code()).to_string();
                            }
                            state.config.launcher_locale = lang.code().to_string();
                            if let Err(e) = state.config.save(&state.paths) {
                                state.status_message = Some((
                                    format!(
                                        "{}: {e}",
                                        tr_set(
                                            is_en,
                                            "Ошибка сохранения настроек",
                                            "Failed to save settings"
                                        )
                                    ),
                                    true,
                                ));
                            }
                        }
                    }
                });

                ui.add_space(12.0);
                ui.separator();
                ui.add_space(12.0);

                // 2. Default Minecraft Game Locale (80+ locales, clean Latin/Cyrillic labels)
                ui.label(
                    RichText::new(format!(
                        "2. {} (80+)",
                        tr("settings_mc_language", &lang_code)
                    ))
                    .color(tokens.text)
                    .strong()
                    .size(14.0),
                );
                ui.label(
                    RichText::new(tr_set(
                        is_en,
                        "Применяется автоматически ко всем новым инстансам и синхронизируется в options.txt перед запуском.",
                        "Applied automatically to new instances and synced into options.txt before launch.",
                    ))
                    .color(tokens.text_muted)
                    .small(),
                );
                ui.add_space(6.0);

                let current_info = find_mc_locale(&state.config.default_mc_locale);
                let current_title = current_info
                    .map(format_mc_locale_clean)
                    .unwrap_or_else(|| state.config.default_mc_locale.clone());

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(tr_set(
                            is_en,
                            "Выбранная локаль Minecraft:",
                            "Selected Minecraft locale:",
                        ))
                        .color(tokens.text),
                    );
                    version_badge(ui, &current_title, tokens.accent);
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                    crate::widgets::paint_vector_icon(
                        ui.painter(),
                        rect,
                        VectorIcon::Search,
                        tokens.accent,
                    );
                    let frame_resp = egui::Frame::new()
                        .fill(tokens.bg_input)
                        .stroke(Stroke::new(1.0_f32, tokens.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(8, 4))
                        .show(ui, |ui| {
                            let width = ui.available_width().max(1.0);
                            ui.add_sized(
                                Vec2::new(width, 28.0),
                                egui::TextEdit::singleline(&mut self.mc_locale_search)
                                    .frame(false)
                                    // The surrounding Frame supplies padding. Egui 0.31 returns
                                    // the inner response rect excluding TextEdit's own margin;
                                    // zeroing that duplicate margin keeps the actual target 28pt.
                                    .margin(egui::Margin::ZERO)
                                    .min_size(Vec2::new(width, 28.0))
                                    .hint_text(tr_set(
                                        is_en,
                                        "Найти язык Minecraft…",
                                        "Find Minecraft language…",
                                    ))
                                    .vertical_align(egui::Align::Center),
                            )
                        });
                    // Register the actual editable widget, not its decorative frame.
                    register_widget(
                        ui,
                        &frame_resp.inner,
                        ElementMeta::new(ElementKind::Input)
                            .id("mc_locale_search")
                            .label(tr_set(
                                is_en,
                                "Поиск языка Minecraft",
                                "Search Minecraft locale",
                            ))
                            .text(self.mc_locale_search.as_str())
                            .fg(tokens.text)
                            .bg(tokens.bg_input),
                    );
                });

                ui.add_space(6.0);
                let search_results = search_mc_locales(&self.mc_locale_search);
                if search_results.is_empty() {
                    ui.label(
                        RichText::new(tr_set(
                            is_en,
                            "Языки не найдены. Попробуйте другой запрос.",
                            "No languages found. Try another search.",
                        ))
                        .color(tokens.text_muted),
                    );
                } else {
                    ui.label(
                        RichText::new(format!(
                            "{}: {}",
                            tr_set(is_en, "Языков", "Languages"),
                            search_results.len()
                        ))
                        .small()
                        .color(tokens.text_muted),
                    );
                    // The full set is browsable when no search is entered.
                    ScrollArea::vertical()
                        .max_height(180.0)
                        .id_salt("mc_locales_scroll")
                        .show(ui, |ui| {
                            for loc in &search_results {
                                let is_active = state.config.default_mc_locale == loc.code;
                                if ui
                                    .selectable_label(is_active, format_mc_locale_clean(loc))
                                    .clicked()
                                {
                                    state.config.default_mc_locale = loc.code.to_string();
                                    save_settings(ui, state, is_en);
                                }
                            }
                        });
                }
            },
        );
    }

    fn render_network_api_settings(&mut self, ui: &mut Ui, state: &mut UiState) {
        let tokens = Tokens::from_config(&state.config.theme);
        let style = ThemeStyleParams::from_config(&state.config.theme);
        let card_r = style.card_corner_radius(state.config.theme.corner_radius);
        let lang_code = state.config.launcher_locale.clone();
        let is_en = lang_code.starts_with("en");

        let info_card = solid_card_frame_with_config(&tokens, &state.config.theme)
            .inner_margin(egui::Margin::same(14));
        show_themed_card(
            ui,
            info_card,
            card_r,
            ui.make_persistent_id("settings_net_info_glass"),
            &style,
            &tokens,
            |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(tr("settings_network", &lang_code))
                        .color(tokens.text)
                        .strong()
                        .size(14.0),
                );
                ui.add_space(8.0);

                ui.label(
                    RichText::new(tr_set(is_en, "Пути данных", "Data Paths"))
                        .color(tokens.text_muted)
                        .small(),
                );
                ui.add_space(4.0);

                let path_rows: [(&str, std::path::PathBuf); 4] = [
                    (
                        tr_set(is_en, "Каталог данных:", "Data directory:"),
                        state.paths.data_dir.clone(),
                    ),
                    (
                        tr_set(is_en, "Инстансы:", "Instances:"),
                        state.paths.instances_dir(),
                    ),
                    (
                        tr_set(is_en, "Конфигурация:", "Config directory:"),
                        state.paths.config_dir.clone(),
                    ),
                    (
                        tr_set(is_en, "Кэш:", "Cache directory:"),
                        state.paths.cache_dir.clone(),
                    ),
                ];

                for (label, path) in path_rows {
                    let display_path =
                        crate::opener::strip_windows_verbatim_prefix(&path.display().to_string());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(label).color(tokens.text_muted).small());
                        if secondary_glass_button(
                            ui,
                            Some(VectorIcon::Folder),
                            tr_set(is_en, "Открыть", "Open"),
                        )
                        .clicked()
                        {
                            if let Err(e) = crate::opener::open_that(&path) {
                                state.status_message = Some((
                                    format!(
                                        "{}: {e}",
                                        tr_set(
                                            is_en,
                                            "Не удалось открыть каталог",
                                            "Could not open directory"
                                        )
                                    ),
                                    true,
                                ));
                            }
                        }
                        if ui
                            .small_button(tr_set(is_en, "Копировать", "Copy"))
                            .clicked()
                        {
                            ui.ctx().copy_text(display_path.to_string());
                            state.status_message = Some((
                                tr_set(is_en, "Путь скопирован", "Path copied").to_owned(),
                                false,
                            ));
                        }
                    });
                    ui.add(
                        egui::Label::new(
                            RichText::new(&display_path)
                                .color(tokens.text)
                                .monospace()
                                .small(),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&display_path);
                    ui.add_space(5.0);
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                ui.label(
                    RichText::new(tr_set(
                        is_en,
                        "Сетевой статус и API",
                        "Network & API Status",
                    ))
                    .color(tokens.text_muted)
                    .small(),
                );
                ui.add_space(4.0);

                let cf_status = if state
                    .config
                    .curseforge_api_key
                    .as_ref()
                    .is_some_and(|k| !k.expose_secret().trim().is_empty())
                {
                    tr_set(is_en, "Пользовательский ключ", "Custom key")
                } else if mq_core::config::is_builtin_cf_key_disabled() {
                    tr_set(is_en, "Отключён", "Disabled")
                } else {
                    tr_set(is_en, "Встроенный ключ активен", "Built-in key active")
                };
                let msa_status = if state.config.effective_ms_client_id().is_some() {
                    tr_set(is_en, "Настроен", "Configured")
                } else {
                    tr_set(is_en, "Не настроен", "Not configured")
                };
                let backend_display = if state.gpu_backend_label.trim().is_empty() {
                    format!("{:?}", state.config.ui_backend)
                } else {
                    state.gpu_backend_label.trim().to_string()
                };

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                    version_badge(
                        ui,
                        &format!(
                            "{}: {}",
                            tr_set(is_en, "HTTP-потоки", "HTTP streams"),
                            state.config.max_connections
                        ),
                        ACCENT_COBALT,
                    );
                    version_badge(ui, &format!("CurseForge: {cf_status}"), tokens.accent);
                    version_badge(ui, &format!("Microsoft OAuth: {msa_status}"), tokens.accent);
                    version_badge(ui, &format!("GPU: {backend_display}"), ACCENT_COBALT);
                });

                ui.add_space(8.0);
                if secondary_glass_button(
                    ui,
                    Some(VectorIcon::Trash),
                    tr_set(is_en, "Очистить временный кэш", "Clear temp cache"),
                )
                .clicked()
                {
                    let _ = state
                        .cmd_sender
                        .send(crate::state::UiWorkerCommand::CleanTempCache);
                }
            },
        );

        ui.add_space(12.0);

        let card = solid_card_frame_with_config(&tokens, &state.config.theme)
            .inner_margin(egui::Margin::same(14));

        show_themed_card(
            ui,
            card,
            card_r,
            ui.make_persistent_id("settings_net_glass"),
            &style,
            &tokens,
            |ui| {
                ui.set_width(ui.available_width());

                egui::CollapsingHeader::new(tr_set(
                    is_en,
                    "Расширенные настройки (для опытных)",
                    "Advanced Settings",
                ))
                .default_open(false)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(tr_set(
                            is_en,
                            "Потоки и соединения",
                            "Threads & Connections",
                        ))
                        .strong(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr_set(
                            is_en,
                            "Максимум параллельных HTTP-соединений:",
                            "Max parallel HTTP connections:",
                        ));
                        if ui
                            .add(egui::Slider::new(
                                &mut state.config.max_connections,
                                4..=128,
                            ))
                            .changed()
                        {
                            let _ = state.config.save(&state.paths);
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(8.0);

                    ui.label(
                        RichText::new(tr_set(
                            is_en,
                            "Графический бэкенд (GUI)",
                            "Graphics Backend (GUI)",
                        ))
                        .strong(),
                    );
                    ui.add_space(4.0);
                    let (auto_label, wgpu_label) = if cfg!(target_os = "windows") {
                        ("Авто (DX12 / Vulkan -> OpenGL)", "DX12 / Vulkan (WGPU)")
                    } else {
                        ("Авто (Vulkan -> OpenGL)", "Vulkan (WGPU)")
                    };
                    let mut changed_backend = false;
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .selectable_value(
                                &mut state.config.ui_backend,
                                GuiBackend::Auto,
                                auto_label,
                            )
                            .clicked()
                        {
                            changed_backend = true;
                        }
                        if ui
                            .selectable_value(
                                &mut state.config.ui_backend,
                                GuiBackend::Vulkan,
                                wgpu_label,
                            )
                            .clicked()
                        {
                            changed_backend = true;
                        }
                        if ui
                            .selectable_value(
                                &mut state.config.ui_backend,
                                GuiBackend::Gl,
                                "OpenGL (Glow)",
                            )
                            .clicked()
                        {
                            changed_backend = true;
                        }
                    });
                    if changed_backend {
                        let _ = state.config.save(&state.paths);
                    }
                });
            },
        );
    }

    fn render_updates_settings(&mut self, ui: &mut Ui, state: &mut UiState) {
        self.apply_pending_update_events(state);
        let lang_code = state.config.launcher_locale.clone();
        let is_en = lang_code.starts_with("en");

        let tokens = Tokens::from_config(&state.config.theme);
        let style = ThemeStyleParams::from_config(&state.config.theme);
        let card_r = style.card_corner_radius(state.config.theme.corner_radius);
        let max_w = ui.available_width().min(640.0);
        ui.allocate_ui_with_layout(
            Vec2::new(max_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let card = solid_card_frame_with_config(&tokens, &state.config.theme)
                    .inner_margin(egui::Margin::same(14));

                show_themed_card(
                    ui,
                    card,
                    card_r,
                    ui.make_persistent_id("settings_updates_glass"),
                    &style,
                    &tokens,
                    |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(tr_set(is_en, "Обновления лаунчера", "Launcher Updates"))
                            .color(tokens.text)
                            .strong()
                            .size(15.0),
                    );
                    ui.add_space(8.0);

                    let is_packaged = mq_update::UpdateManager::is_packaged_install();
                    if is_packaged {
                        let pkg_notice = if cfg!(target_os = "windows") {
                            "Лаунчер установлен через системный каталог / менеджер пакетов (например, winget или Program Files). Для обновления используйте менеджер пакетов или установщик."
                        } else {
                            "Лаунчер установлен через системный пакетный менеджер (/usr/). Для обновления используйте пакетный менеджер вашей системы."
                        };
                        ui.label(RichText::new(pkg_notice).color(tokens.warning));
                        ui.add_space(8.0);
                        if secondary_glass_button(ui, Some(VectorIcon::Globe), "Открыть страницу релизов на GitHub").clicked() {
                            let _ = crate::opener::open_that("https://github.com/MrQuster/MQ-Launcher/releases");
                        }
                    } else {
                        ui.label(RichText::new(format!("Текущая версия: v{}", env!("CARGO_PKG_VERSION"))).color(tokens.text_muted));
                        ui.add_space(6.0);

                        if let Some(ref status) = self.update_check_result {
                            ui.label(RichText::new(status).color(tokens.text));
                            ui.add_space(6.0);
                        }

                        if self.is_checking_update {
                            ui.label(RichText::new("Проверка наличия обновлений...").color(ACCENT_COBALT));
                        } else if let Some(ref asset) = self.available_update.clone() {
                            ui.label(RichText::new(format!("Доступна новая версия: v{}", asset.version)).color(tokens.accent).strong());
                            if !asset.release_notes.is_empty() {
                                ui.add_space(4.0);
                                ui.label(RichText::new("Список изменений:").small().color(tokens.text_muted));
                                egui::Frame::new()
                                    .fill(tokens.bg_input)
                                    .stroke(Stroke::new(1.0_f32, tokens.border))
                                    .corner_radius(crate::theme::RADIUS_CARD)
                                    .inner_margin(egui::Margin::same(8))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(&asset.release_notes).color(tokens.text).small());
                                    });
                            }
                            ui.add_space(8.0);

                            if self.is_downloading_update {
                                ui.label(RichText::new("Загрузка и установка обновления...").color(ACCENT_COBALT));
                                crate::components::render_progress_bar(ui, &tokens, self.update_progress, 6.0_f32);
                            } else if primary_emerald_button(ui, Some(VectorIcon::Download), "Обновить лаунчер сейчас").clicked() {
                                self.is_downloading_update = true;
                                self.update_progress = 0.0;
                                let _ = state.cmd_sender.send(
                                    crate::state::UiWorkerCommand::DownloadLauncherUpdate {
                                        asset: Box::new(asset.clone()),
                                    },
                                );
                            }
                        } else if secondary_glass_button(ui, Some(VectorIcon::Refresh), "Проверить сейчас").clicked() {
                            self.is_checking_update = true;
                            self.update_check_result = None;
                            let _ = state.cmd_sender.send(
                                crate::state::UiWorkerCommand::CheckLauncherUpdate {
                                    current_version: env!("CARGO_PKG_VERSION").to_string(),
                                },
                            );
                        }

                        // Check if rollback is available (`<exe>.old` on Windows/Linux or `<stem>.old`)
                        if let Ok(exe) = std::env::current_exe() {
                            if rollback_backup_exists(&exe) {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(8.0);
                                ui.label(RichText::new("Доступна предыдущая сохранённая версия.").color(tokens.text_muted).small());
                                if secondary_glass_button(ui, Some(VectorIcon::Refresh), "Откатить до предыдущей версии").clicked() {
                                    if let Ok(()) = mq_update::UpdateManager::rollback() {
                                        state.status_message = Some(("Успешный откат к предыдущей версии. Перезапустите лаунчер.".to_string(), false));
                                    } else {
                                        state.status_message = Some(("Ошибка при откате к предыдущей версии".to_string(), true));
                                    }
                                }
                            }
                        }
                    }
                    },
                );

                ui.add_space(12.0);
                self.render_uninstall_card(ui, state, &tokens);
            },
        );
    }

    fn render_uninstall_card(&mut self, ui: &mut Ui, state: &mut UiState, tokens: &Tokens) {
        let style = ThemeStyleParams::from_config(&state.config.theme);
        let card_r = style.card_corner_radius(state.config.theme.corner_radius);
        let card = solid_card_frame_with_config(tokens, &state.config.theme)
            .inner_margin(egui::Margin::same(14));

        show_themed_card(
            ui,
            card,
            card_r,
            ui.make_persistent_id("settings_uninstall_glass"),
            &style,
            tokens,
            |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("Удаление MQ Launcher")
                        .color(tokens.text)
                        .strong()
                        .size(15.0),
                );
                ui.add_space(6.0);
                ui.label(
                RichText::new(
                    "Удаляет бинарник лаунчера, ярлык и иконку в системе (Linux и Windows). Инстансы Minecraft, моды, миры и аккаунты по умолчанию сохраняются.",
                )
                .color(tokens.text_muted)
                .small(),
            );
                ui.add_space(8.0);

                ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                if secondary_glass_button(
                    ui,
                    Some(VectorIcon::Copy),
                    "Скопировать команду удаления (Терминал / PowerShell)",
                )
                .clicked()
                {
                    let cmd = if cfg!(target_os = "windows") {
                        "$env:MQ_UNINSTALL=1; irm https://github.com/MrQuster/MQ-Launcher/releases/latest/download/install.ps1 | iex"
                    } else {
                        "curl -fsSL https://github.com/MrQuster/MQ-Launcher/releases/latest/download/install.sh | sh -s -- --uninstall"
                    };
                    ui.ctx().copy_text(cmd.to_string());
                    state.status_message =
                        Some(("Команда удаления скопирована в буфер обмена".to_string(), false));
                }

                if !self.confirm_uninstall
                    && secondary_glass_button(
                        ui,
                        Some(VectorIcon::Trash),
                        "Удалить лаунчер...",
                    )
                    .clicked()
                {
                    self.confirm_uninstall = true;
                }
            });

                if self.confirm_uninstall {
                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut self.uninstall_purge_data,
                        "Также удалить все инстансы, моды, сохранения миров и настройки",
                    );
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                        if secondary_glass_button(
                            ui,
                            Some(VectorIcon::Trash),
                            "Подтвердить удаление",
                        )
                        .clicked()
                        {
                            match mq_update::UpdateManager::uninstall(
                                &state.paths.data_dir,
                                &state.paths.config_dir,
                                &state.paths.cache_dir,
                                self.uninstall_purge_data,
                                false,
                            ) {
                                Ok(_) => std::process::exit(0),
                                Err(e) => {
                                    state.status_message =
                                        Some((format!("Ошибка удаления: {e}"), true));
                                    self.confirm_uninstall = false;
                                }
                            }
                        }
                        if secondary_glass_button(ui, None, "Отмена").clicked() {
                            self.confirm_uninstall = false;
                            self.uninstall_purge_data = false;
                        }
                    });
                }
            },
        );
    }

    fn render_about_settings(&mut self, ui: &mut Ui, state: &mut UiState) {
        let tokens = Tokens::from_config(&state.config.theme);
        let style = ThemeStyleParams::from_config(&state.config.theme);
        let card_r = style.card_corner_radius(state.config.theme.corner_radius);
        let max_w = ui.available_width().min(780.0);
        ui.allocate_ui_with_layout(
            Vec2::new(max_w, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                // Centered Serpantinum-style emblem + title + version header directly over the blurred canvas
                ui.vertical_centered(|ui| {
                    ui.add_space(6.0);
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), egui::Sense::hover());
                    crate::sidebar::paint_mq_emblem(ui.painter(), rect, &tokens);
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new("MQ Launcher")
                            .strong()
                            .size(21.0)
                            .color(tokens.text),
                    );
                    ui.label(
                        RichText::new(format!("v{}  •  от MrQuster", env!("CARGO_PKG_VERSION")))
                            .color(tokens.text_muted)
                            .size(12.5),
                    );
                });

                ui.add_space(14.0);

                // Two-column compact Liquid Glass info tiles (Serpantinum AboutTab style)
                let backend_display = if state.gpu_backend_label.trim().is_empty() {
                    format!("{:?}", state.config.ui_backend)
                } else {
                    state.gpu_backend_label.trim().to_string()
                };
                let data_dir_display = crate::opener::strip_windows_verbatim_prefix(
                    &state.paths.data_dir.display().to_string(),
                );
                let tiles: [(&str, String); 6] = [
                    ("Версия", format!("v{}", env!("CARGO_PKG_VERSION"))),
                    ("Графический бэкенд", backend_display.clone()),
                    (
                        "ОС / Архитектура",
                        format!("{} ({})", std::env::consts::OS, std::env::consts::ARCH),
                    ),
                    ("Автор", "MrQuster".to_string()),
                    ("Лицензия", "MIT License".to_string()),
                    ("Каталог данных", data_dir_display),
                ];

                let render_tile = |ui: &mut Ui, idx: usize, label: &str, value: &str| {
                    let tile_frame = solid_card_frame_with_config(&tokens, &state.config.theme)
                        .inner_margin(egui::Margin::symmetric(12, 9));
                    show_themed_card(
                        ui,
                        tile_frame,
                        card_r,
                        ui.make_persistent_id(("settings_about_tile", idx)),
                        &style,
                        &tokens,
                        |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(label)
                                        .color(tokens.text_muted)
                                        .size(12.5),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(value)
                                                    .color(tokens.text)
                                                    .strong()
                                                    .size(12.5),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                            });
                        },
                    );
                };

                for row_idx in (0..tiles.len()).step_by(2) {
                    ui.columns(2, |cols| {
                        let (l0, v0) = &tiles[row_idx];
                        render_tile(&mut cols[0], row_idx, l0, v0);
                        if let Some((l1, v1)) = tiles.get(row_idx + 1) {
                            render_tile(&mut cols[1], row_idx + 1, l1, v1);
                        }
                    });
                    ui.add_space(8.0);
                }

                ui.add_space(6.0);

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);

                    if secondary_glass_button(ui, Some(VectorIcon::User), "MrQuster (GitHub)")
                        .clicked()
                    {
                        let _ = crate::opener::open_that("https://github.com/MrQuster");
                    }
                    if secondary_glass_button(ui, Some(VectorIcon::Globe), "MrQuster/MQ-Launcher").clicked()
                    {
                        let _ = crate::opener::open_that("https://github.com/MrQuster/MQ-Launcher");
                    }
                    if secondary_glass_button(ui, Some(VectorIcon::Download), "Релизы").clicked()
                    {
                        let _ = crate::opener::open_that("https://github.com/MrQuster/MQ-Launcher/releases");
                    }
                    if secondary_glass_button(ui, Some(VectorIcon::Warning), "Сообщить об ошибке")
                        .clicked()
                    {
                        let _ = crate::opener::open_that("https://github.com/MrQuster/MQ-Launcher/issues");
                    }
                    if secondary_glass_button(
                        ui,
                        Some(VectorIcon::Copy),
                        "Скопировать диагностику",
                    )
                    .clicked()
                    {
                        let diag = format!(
                            "MQ Launcher v{}\nOS: {} ({})\nGUI Backend: {} (config: {:?})\nPaths: Data={:?}, Instances={:?}",
                            env!("CARGO_PKG_VERSION"),
                            std::env::consts::OS,
                            std::env::consts::ARCH,
                            backend_display,
                            state.config.ui_backend,
                            state.paths.data_dir,
                            state.paths.instances_dir(),
                        );
                        ui.ctx().copy_text(diag);
                        state.status_message = Some((
                            "Диагностическая информация скопирована в буфер обмена".to_string(),
                            false,
                        ));
                    }
                });
            },
        );
    }
}

fn save_settings(ui: &Ui, state: &mut UiState, is_en: bool) {
    match state.config.save(&state.paths) {
        Ok(()) => {
            apply_theme(ui.ctx(), &state.config.theme);
            state.status_message = Some((
                tr_set(is_en, "Настройки сохранены", "Settings saved").to_owned(),
                false,
            ));
        }
        Err(e) => {
            state.status_message = Some((
                format!(
                    "{}: {e}",
                    tr_set(
                        is_en,
                        "Ошибка сохранения настроек",
                        "Failed to save settings"
                    )
                ),
                true,
            ));
        }
    }
}

fn locale_follows_launcher(launcher_locale: &str, mc_locale: &str) -> bool {
    mq_meta::launcher_locale_to_mc_locale(launcher_locale).eq_ignore_ascii_case(mc_locale)
}

fn reconcile_ram(min: &mut u32, max: &mut u32, min_changed: bool) {
    if *min > *max {
        if min_changed {
            *max = *min;
        } else {
            *min = *max;
        }
    }
}

fn rollback_backup_exists(exe: &std::path::Path) -> bool {
    if exe.with_extension("old").exists() {
        return true;
    }
    exe.file_name().is_some_and(|name| {
        let mut appended = name.to_os_string();
        appended.push(".old");
        exe.with_file_name(appended).exists()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_locale_leaves_explicit_game_language_alone() {
        assert!(locale_follows_launcher("ru", "ru_ru"));
        assert!(locale_follows_launcher("en", "en_us"));
        assert!(!locale_follows_launcher("ru", "uk_ua"));
    }

    #[test]
    fn changing_either_ram_endpoint_never_produces_an_invalid_range() {
        let (mut min, mut max) = (8192, 4096);
        reconcile_ram(&mut min, &mut max, true);
        assert_eq!((min, max), (8192, 8192));
        max = 2048;
        reconcile_ram(&mut min, &mut max, false);
        assert_eq!((min, max), (2048, 2048));
    }

    #[test]
    fn glass_slider_supports_keyboard_endpoints() {
        let ctx = egui::Context::default();
        let theme = ThemeConfig::default();
        let tokens = Tokens::from_config(&theme);
        let style = ThemeStyleParams::from_config(&theme);
        let mut value = 0.5;
        for key in [
            None,
            Some(egui::Key::End),
            Some(egui::Key::ArrowLeft),
            Some(egui::Key::Home),
        ] {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(375.0, 180.0),
                )),
                ..Default::default()
            };
            if let Some(key) = key {
                input.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response = liquid_glass_slider(
                        ui,
                        "qa_keyboard_slider",
                        &mut value,
                        0.0..=1.0,
                        2,
                        "",
                        &tokens,
                        &style,
                        150.0,
                    );
                    if key.is_none() {
                        response.request_focus();
                    }
                });
            });
            match key {
                Some(egui::Key::End) => assert_eq!(value, 1.0),
                Some(egui::Key::ArrowLeft) => assert!(value < 1.0 && value > 0.0),
                Some(egui::Key::Home) => assert_eq!(value, 0.0),
                _ => {}
            }
        }
    }

    #[cfg(feature = "test-hooks")]
    #[test]
    fn locale_search_and_save_fit_narrow_hidpi_settings_view() {
        use crate::components::registry::{begin_frame, end_frame, last_snapshot};
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = mq_core::MqPaths::with_root(tmp.path().to_path_buf());
        let config = mq_core::AppConfig::default();
        let pool = std::sync::Arc::new(mq_sched::ComputePool::new(2));
        let mut state = UiState::new(paths, config, pool).expect("ui state");
        for (width, scale, locale) in [(430.0_f32, 1.0_f32, "ru"), (650.0, 1.5, "en")] {
            let ctx = egui::Context::default();
            ctx.set_pixels_per_point(scale);
            state.config.launcher_locale = locale.to_owned();
            let mut view = SettingsView {
                active_section: Some(SettingsSection::Localization),
                ..Default::default()
            };
            for i in 0..4 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(width, 720.0),
                    )),
                    time: Some(i as f64 * 0.15),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    begin_frame(ctx);
                    egui::CentralPanel::default().show(ctx, |ui| {
                        view.ui(ui, &mut state);
                    });
                    end_frame(ctx, i);
                });
            }
            let snapshot = last_snapshot(&ctx).expect("settings snapshot");
            let search = snapshot
                .elements
                .iter()
                .find(|e| e.id == "mc_locale_search")
                .expect("actual locale input registered");
            assert!(
                search.visible && !search.clipped,
                "locale search clipped at {width} logical points: {:?}",
                search.rect
            );
            assert!(
                search.rect.h >= 28.0,
                "input target height: {:?}",
                search.rect
            );
            assert!(
                search.rect.x + search.rect.w <= width + 1.0,
                "locale input extends beyond window"
            );
            let save = snapshot
                .elements
                .iter()
                .find(|e| e.label == tr("btn_save", locale))
                .expect("Save button");
            assert!(
                save.visible && !save.clipped,
                "Save must stay visible above the settings scroll"
            );
        }
    }

    #[test]
    fn rollback_backup_detects_both_windows_exe_old_and_unix_old() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let win_exe = tmp.path().join("mq.exe");
        assert!(!rollback_backup_exists(&win_exe));

        let win_backup = tmp.path().join("mq.exe.old");
        std::fs::write(&win_backup, b"old").expect("write mq.exe.old");
        assert!(rollback_backup_exists(&win_exe));

        std::fs::remove_file(&win_backup).expect("remove mq.exe.old");
        let legacy_backup = tmp.path().join("mq.old");
        std::fs::write(&legacy_backup, b"old").expect("write mq.old");
        assert!(rollback_backup_exists(&win_exe));
    }
}
