//! Theme style parameters (`ThemeStyleParams`) and optical **Liquid Glass** renderer
//! using hardware-accelerated WGSL shaders via `egui_wgpu::CallbackTrait` (`PaintCallback`),
//! with an automatic `egui::Mesh` + CPU-blur fallback when running under `egui_glow` / OpenGL.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use egui::epaint::{Mesh, Vertex};
use egui::{
    Color32, Context, CornerRadius, Id, InnerResponse, Painter, Pos2, Rect, Shape, Stroke,
    StrokeKind, TextureId, Ui,
};
use mq_core::{LiquidGlassConfig, ThemeConfig, ThemePreset};

use crate::theme::{
    active_glass_stage, blend_color, is_wgpu_glass_available, ActiveGlassStage,
    GlassElementUniforms, LiquidGlassGpuResources, SceneFill, ScenePanel, Tokens,
};

/// Active blurred wallpaper texture info shared between background painting and glass overlays.
#[derive(Clone, Copy, Debug)]
pub struct ActiveBackdropTexture {
    pub tex_id: TextureId,
    pub screen_rect: Rect,
    pub uv_rect: Rect,
}

#[inline]
pub fn store_active_backdrop_texture(ctx: &Context, active: Option<ActiveBackdropTexture>) {
    let key = Id::new("mq_active_glass_backdrop_tex");
    ctx.data_mut(|d| {
        d.insert_temp(key, active);
    });
}

#[inline]
pub fn active_backdrop_texture(ctx: &Context) -> Option<ActiveBackdropTexture> {
    ctx.data(|d| {
        d.get_temp::<Option<ActiveBackdropTexture>>(Id::new("mq_active_glass_backdrop_tex"))
            .flatten()
    })
}

/// Complete visual effect and transparency parameters derived from [`ThemeConfig`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeStyleParams {
    pub preset: ThemePreset,
    /// Enable compositor-level window framebuffer transparency (`clear_color = transparent`).
    pub compositor_transparent: bool,
    /// Opacity factor (`0.35..=1.0`) for main window backdrop tint.
    pub window_alpha: f32,
    /// Opacity factor (`0.35..=1.0`) for left sidebar surface.
    pub sidebar_alpha: f32,
    /// Opacity factor (`0.35..=1.0`) for cards and panels.
    pub surface_alpha: f32,
    /// Opacity factor (`0.35..=1.0`) for bottom HUD bar.
    pub hud_alpha: f32,
    /// Opacity factor (`0.75..=1.0`) for modal dialogs to preserve legibility.
    pub modal_alpha: f32,
    /// Opacity factor (`0.55..=1.0`) for text inputs / recessed fields.
    pub input_alpha: f32,
    /// Simulated backdrop blur / frosted diffusion strength (`0.0..=1.0`).
    pub backdrop_blur_strength: f32,
    /// Draw Serpantinum optical glass bevel refraction + directional hairline rim.
    pub refraction_border: bool,
    /// Silvery primary rim highlight (`lightDir = normalize(-0.55, -0.83)`).
    pub refraction_top_left: Color32,
    /// Softer bottom counter-reflection rim (`0.55 * spec`).
    pub refraction_bottom_right: Color32,
    /// Subtle meniscus sheen alpha (`0..=255`).
    pub inner_sheen_alpha: u8,
    /// Enables gentle ambient fallback gradient when no wallpaper image is active.
    pub animated_ambient_bg: bool,
    pub ambient_lobe_a: Color32,
    pub ambient_lobe_b: Color32,
    pub ambient_lobe_c: Color32,
    /// Smoothly steers directional bevel highlight toward hovered cursor (`mix(lightDir, cursorDir, hover * 0.4)`).
    pub cursor_specular_glow: bool,
    pub specular_radius_card: f32,
    pub specular_radius_button: f32,
    pub specular_intensity: f32,
    /// Effective card corner radius in logical points (Liquid Glass uses `12..=32`, default `24`).
    pub card_radius: f32,
    /// Live optical parameters for the Liquid Glass shader pipeline.
    pub liquid_glass: LiquidGlassConfig,
}

impl Default for ThemeStyleParams {
    fn default() -> Self {
        Self::opaque_solid(ThemePreset::MatteDark, 1.0, 1.0)
    }
}

impl ThemeStyleParams {
    fn opaque_solid(preset: ThemePreset, window_opacity: f32, card_opacity: f32) -> Self {
        let win_a = crate::state::safe_clamp_f32(window_opacity, 0.35, 1.0);
        let card_a = crate::state::safe_clamp_f32(card_opacity, 0.35, 1.0);
        Self {
            preset,
            compositor_transparent: win_a < 0.995,
            window_alpha: win_a,
            sidebar_alpha: (win_a + 0.06).min(1.0),
            surface_alpha: card_a,
            hud_alpha: (win_a + 0.08).min(1.0),
            modal_alpha: card_a.max(0.92),
            input_alpha: card_a.max(0.85),
            backdrop_blur_strength: 0.0,
            refraction_border: false,
            refraction_top_left: Color32::TRANSPARENT,
            refraction_bottom_right: Color32::TRANSPARENT,
            inner_sheen_alpha: 0,
            animated_ambient_bg: false,
            ambient_lobe_a: Color32::TRANSPARENT,
            ambient_lobe_b: Color32::TRANSPARENT,
            ambient_lobe_c: Color32::TRANSPARENT,
            cursor_specular_glow: false,
            specular_radius_card: 0.0,
            specular_radius_button: 0.0,
            specular_intensity: 0.0,
            card_radius: 8.0,
            liquid_glass: LiquidGlassConfig::default(),
        }
    }

    /// Liquid Glass optical style:
    /// real refracting panels, inward-magnifying lenses, 3D ray-traced thick glass slabs,
    /// full-pill capsule controls, and `24px` continuous card corners.
    pub fn liquid_glass(cfg: &ThemeConfig) -> Self {
        let win_a = crate::state::safe_clamp_f32(cfg.window_opacity, 0.35, 1.0);
        let card_a = crate::state::safe_clamp_f32(cfg.card_opacity, 0.14, 1.0);
        let glow_factor = crate::state::safe_clamp_f32(cfg.border_glow, 0.10, 1.0);
        Self {
            preset: ThemePreset::LiquidGlass,
            compositor_transparent: true,
            window_alpha: win_a,
            sidebar_alpha: (win_a * 0.56).clamp(0.28, 0.76),
            surface_alpha: card_a,
            hud_alpha: (win_a * 0.60).clamp(0.32, 0.80),
            modal_alpha: (card_a + 0.44).clamp(0.46, 0.92),
            input_alpha: (card_a + 0.12).clamp(0.30, 0.74),
            backdrop_blur_strength: 0.88,
            refraction_border: true,
            refraction_top_left: Color32::from_rgba_unmultiplied(
                255,
                255,
                255,
                (128.0 * (0.68 + 0.32 * glow_factor)).round().min(165.0) as u8,
            ),
            refraction_bottom_right: Color32::from_rgba_unmultiplied(
                232,
                238,
                248,
                (76.0 * (0.65 + 0.35 * glow_factor)).round().min(108.0) as u8,
            ),
            inner_sheen_alpha: 22,
            animated_ambient_bg: true,
            ambient_lobe_a: Color32::from_rgb(0x28, 0x2C, 0x36),
            ambient_lobe_b: Color32::from_rgb(0x1E, 0x22, 0x2B),
            ambient_lobe_c: Color32::from_rgb(0x24, 0x2A, 0x35),
            cursor_specular_glow: true,
            specular_radius_card: 180.0,
            specular_radius_button: 110.0,
            specular_intensity: 0.22 + glow_factor * 0.12,
            card_radius: crate::state::safe_clamp_f32(cfg.corner_radius, 12.0, 32.0),
            liquid_glass: cfg.liquid_glass,
        }
    }

    /// Lightweight Translucent theme: clean compositor window tint without glares or motion.
    pub fn translucent(cfg: &ThemeConfig) -> Self {
        let win_a = crate::state::safe_clamp_f32(cfg.window_opacity, 0.35, 1.0);
        let card_a = crate::state::safe_clamp_f32(cfg.card_opacity, 0.35, 1.0);
        Self {
            preset: ThemePreset::Translucent,
            compositor_transparent: true,
            window_alpha: win_a,
            sidebar_alpha: (win_a + 0.04).clamp(0.45, 0.92),
            surface_alpha: card_a,
            hud_alpha: (win_a + 0.08).clamp(0.50, 0.94),
            modal_alpha: (card_a + 0.18).clamp(0.88, 0.97),
            input_alpha: (card_a + 0.08).clamp(0.70, 0.94),
            backdrop_blur_strength: 0.25,
            refraction_border: false,
            refraction_top_left: Color32::TRANSPARENT,
            refraction_bottom_right: Color32::TRANSPARENT,
            inner_sheen_alpha: 0,
            animated_ambient_bg: false,
            ambient_lobe_a: Color32::TRANSPARENT,
            ambient_lobe_b: Color32::TRANSPARENT,
            ambient_lobe_c: Color32::TRANSPARENT,
            cursor_specular_glow: false,
            specular_radius_card: 0.0,
            specular_radius_button: 0.0,
            specular_intensity: 0.0,
            card_radius: crate::state::safe_clamp_f32(cfg.corner_radius, 0.0, 16.0),
            liquid_glass: cfg.liquid_glass,
        }
    }

    /// Resolves style parameters from [`ThemeConfig`].
    pub fn from_config(cfg: &ThemeConfig) -> Self {
        match cfg.preset {
            ThemePreset::LiquidGlass => Self::liquid_glass(cfg),
            ThemePreset::Translucent => Self::translucent(cfg),
            other => Self::opaque_solid(other, cfg.window_opacity, cfg.card_opacity),
        }
    }

    /// Reads the active [`ThemeStyleParams`] stored in `ctx` by `apply_theme`.
    pub fn active(ctx: &Context) -> Self {
        ctx.data(|d| d.get_temp::<Self>(Id::new("mq_active_theme_style")))
            .unwrap_or_default()
    }

    /// Card rounding (`12..=32px`, default `24px` in Liquid Glass).
    #[inline]
    pub fn card_corner_radius(&self, base_radius: f32) -> CornerRadius {
        let clamped = if self.refraction_border {
            let eff = if base_radius <= 8.5 {
                self.card_radius
            } else {
                base_radius
            };
            crate::state::safe_clamp_f32(eff, 12.0, 32.0)
        } else {
            crate::state::safe_clamp_f32(base_radius, 0.0, 16.0)
        };
        CornerRadius::same(clamped.round() as u8)
    }

    /// Control rounding (full capsule pill in Liquid Glass).
    #[inline]
    pub fn control_corner_radius(&self, height: f32, fallback: CornerRadius) -> CornerRadius {
        if self.refraction_border {
            let h = if height.is_finite() { height } else { 32.0 };
            CornerRadius::same((h * 0.5).round().clamp(6.0, 28.0) as u8)
        } else {
            fallback
        }
    }

    /// Modal sheet rounding (`24px` in Liquid Glass).
    #[inline]
    pub fn modal_corner_radius(&self, fallback: CornerRadius) -> CornerRadius {
        if self.refraction_border {
            CornerRadius::same(24)
        } else {
            fallback
        }
    }

    #[inline]
    pub fn window_fill(&self, tokens: &Tokens) -> Color32 {
        with_alpha(tokens.bg_app, self.window_alpha)
    }

    #[inline]
    pub fn sidebar_fill(&self, tokens: &Tokens) -> Color32 {
        with_alpha(tokens.bg_sidebar, self.sidebar_alpha)
    }

    #[inline]
    pub fn surface_fill(&self, tokens: &Tokens) -> Color32 {
        with_alpha(tokens.bg_surface, self.surface_alpha)
    }

    #[inline]
    pub fn surface_hover_fill(&self, tokens: &Tokens) -> Color32 {
        let hover_alpha = (self.surface_alpha + if self.refraction_border { 0.10 } else { 0.07 })
            .clamp(0.32, 1.0);
        with_alpha(tokens.bg_surface_hover, hover_alpha)
    }

    #[inline]
    pub fn input_fill(&self, tokens: &Tokens) -> Color32 {
        with_alpha(tokens.bg_input, self.input_alpha)
    }

    #[inline]
    pub fn hud_fill(&self, tokens: &Tokens) -> Color32 {
        with_alpha(tokens.bg_sidebar, self.hud_alpha)
    }

    #[inline]
    pub fn modal_fill(&self, tokens: &Tokens) -> Color32 {
        with_alpha(tokens.bg_surface, self.modal_alpha)
    }

    /// Computes primary action button fill honoring translucency and hover state (`0.0..=1.0`).
    pub fn primary_button_fill(&self, tokens: &Tokens, hover_t: f32) -> Color32 {
        let t = 0.16 + 0.14 * hover_t.clamp(0.0, 1.0);
        let rgb = blend_color(tokens.bg_surface, tokens.accent, t);
        if self.refraction_border {
            let a = (self.surface_alpha + 0.12 + 0.08 * hover_t).clamp(0.36, 0.85);
            with_alpha(rgb, a)
        } else {
            with_alpha(rgb, self.surface_alpha.max(0.84))
        }
    }

    /// Computes secondary button fill honoring translucency and hover state (`0.0..=1.0`).
    pub fn secondary_button_fill(&self, tokens: &Tokens, hover_t: f32) -> Color32 {
        let rgb = blend_color(
            tokens.bg_surface,
            tokens.bg_surface_hover,
            hover_t.clamp(0.0, 1.0),
        );
        let a = if self.refraction_border {
            (self.surface_alpha + 0.08 * hover_t).clamp(0.32, 0.82)
        } else {
            self.surface_alpha
        };
        with_alpha(rgb, a)
    }
}

#[inline]
pub fn with_alpha(color: Color32, alpha_norm: f32) -> Color32 {
    let a = (crate::state::safe_clamp_f32(alpha_norm, 0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a)
}

#[inline]
pub fn clamp_glass_chroma(c: Color32) -> Color32 {
    let r = c.r() as f32 / 255.0;
    let g = c.g() as f32 / 255.0;
    let b = c.b() as f32 / 255.0;
    let cmax = r.max(g).max(b);
    let cmin = r.min(g).min(b);
    let delta = cmax - cmin;
    if cmax <= 0.24 || delta <= 1e-4 {
        return c;
    }
    let sat = delta / cmax;
    let max_sat = 0.41_f32;
    if sat <= max_sat {
        return c;
    }
    let scale = max_sat / sat;
    let nr = cmax - (cmax - r) * scale;
    let ng = cmax - (cmax - g) * scale;
    let nb = cmax - (cmax - b) * scale;
    Color32::from_rgba_unmultiplied(
        (nr * 255.0).round().clamp(0.0, 255.0) as u8,
        (ng * 255.0).round().clamp(0.0, 255.0) as u8,
        (nb * 255.0).round().clamp(0.0, 255.0) as u8,
        c.a(),
    )
}

/// Evaluates calm graphite fallback gradient when no wallpaper image is active.
pub fn sample_liquid_glass_wallpaper(
    nx: f32,
    ny: f32,
    _time: f32,
    style: &ThemeStyleParams,
    tokens: &Tokens,
) -> Color32 {
    let fx = nx.clamp(0.0, 1.0);
    let fy = ny.clamp(0.0, 1.0);
    let d1 = ((fx - 0.25).powi(2) + (fy - 0.20).powi(2)).sqrt();
    let d2 = ((fx - 0.78).powi(2) + (fy - 0.76).powi(2)).sqrt();
    let w1 = (1.0 - d1 / 1.1).max(0.0).powf(1.6) * 0.45;
    let w2 = (1.0 - d2 / 1.1).max(0.0).powf(1.6) * 0.35;
    let base = blend_color(tokens.bg_app, style.ambient_lobe_b, w2);
    clamp_glass_chroma(blend_color(base, style.ambient_lobe_a, w1))
}

/// Renders calm fallback graphite gradient when no wallpaper texture is loaded.
pub fn paint_liquid_glass_ambient_backdrop(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    style: &ThemeStyleParams,
    tokens: &Tokens,
    deterministic: bool,
) {
    if !rect.is_positive() {
        return;
    }

    let _ = deterministic;
    let cols = 8usize;
    let rows = 6usize;
    let mut mesh = Mesh::default();
    let alpha_u8 =
        (crate::state::safe_clamp_f32(style.window_alpha, 0.35, 1.0) * 255.0).round() as u8;

    for r in 0..=rows {
        let fy = (r as f32) / (rows as f32);
        let y = rect.top() + rect.height() * fy;
        for c in 0..=cols {
            let fx = (c as f32) / (cols as f32);
            let x = rect.left() + rect.width() * fx;
            let col = sample_liquid_glass_wallpaper(fx, fy, 0.0, style, tokens);
            mesh.vertices.push(Vertex {
                pos: Pos2::new(x, y),
                uv: Pos2::ZERO,
                color: Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), alpha_u8),
            });
        }
    }

    let stride = (cols + 1) as u32;
    for r in 0..(rows as u32) {
        for c in 0..(cols as u32) {
            let i0 = r * stride + c;
            let i1 = i0 + 1;
            let i2 = i0 + stride;
            let i3 = i2 + 1;
            mesh.add_triangle(i0, i1, i2);
            mesh.add_triangle(i1, i3, i2);
        }
    }
    painter.add(mesh);
    let _ = ctx;
}

/// Renders a clean, uniform tinted backdrop for the **Translucent** preset (no glares or motion).
pub fn paint_translucent_clean_backdrop(
    painter: &Painter,
    rect: Rect,
    style: &ThemeStyleParams,
    tokens: &Tokens,
) {
    if !rect.is_positive() {
        return;
    }

    let top_col = blend_color(tokens.bg_app, tokens.bg_surface, 0.18);
    let bot_col = blend_color(tokens.bg_app, Color32::BLACK, 0.08);
    let a = (crate::state::safe_clamp_f32(style.window_alpha, 0.35, 1.0) * 255.0).round() as u8;

    let top_rgba = Color32::from_rgba_unmultiplied(top_col.r(), top_col.g(), top_col.b(), a);
    let bot_rgba = Color32::from_rgba_unmultiplied(bot_col.r(), bot_col.g(), bot_col.b(), a);

    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex {
        pos: rect.left_top(),
        uv: Pos2::ZERO,
        color: top_rgba,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_top(),
        uv: Pos2::ZERO,
        color: top_rgba,
    });
    mesh.vertices.push(Vertex {
        pos: rect.left_bottom(),
        uv: Pos2::ZERO,
        color: bot_rgba,
    });
    mesh.vertices.push(Vertex {
        pos: rect.right_bottom(),
        uv: Pos2::ZERO,
        color: bot_rgba,
    });
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(mesh);
}

#[inline]
fn screen_pos_to_uv(pos: Pos2, backdrop: &ActiveBackdropTexture) -> Pos2 {
    let sw = backdrop.screen_rect.width().max(1.0);
    let sh = backdrop.screen_rect.height().max(1.0);
    let nx = ((pos.x - backdrop.screen_rect.left()) / sw).clamp(0.0, 1.0);
    let ny = ((pos.y - backdrop.screen_rect.top()) / sh).clamp(0.0, 1.0);
    Pos2::new(
        (backdrop.uv_rect.left() + backdrop.uv_rect.width() * nx).clamp(0.002, 0.998),
        (backdrop.uv_rect.top() + backdrop.uv_rect.height() * ny).clamp(0.002, 0.998),
    )
}

/// Builds the exact rounded ring points `(pos, outward_normal)` around `rect` with corner radius `r`.
fn build_rounded_perimeter_ring(
    rect: Rect,
    r: f32,
    steps_per_corner: usize,
) -> Vec<(Pos2, egui::Vec2)> {
    let r = r.clamp(0.0, (rect.width().min(rect.height()) * 0.49).max(0.0));
    if r < 1.0 {
        return vec![
            (rect.left_top(), egui::vec2(-0.707, -0.707)),
            (rect.right_top(), egui::vec2(0.707, -0.707)),
            (rect.right_bottom(), egui::vec2(0.707, 0.707)),
            (rect.left_bottom(), egui::vec2(-0.707, 0.707)),
        ];
    }

    let corners = [
        (
            Pos2::new(rect.left() + r, rect.top() + r),
            std::f32::consts::PI,
            std::f32::consts::FRAC_PI_2 * 3.0,
        ),
        (
            Pos2::new(rect.right() - r, rect.top() + r),
            std::f32::consts::FRAC_PI_2 * 3.0,
            std::f32::consts::TAU,
        ),
        (
            Pos2::new(rect.right() - r, rect.bottom() - r),
            0.0_f32,
            std::f32::consts::FRAC_PI_2,
        ),
        (
            Pos2::new(rect.left() + r, rect.bottom() - r),
            std::f32::consts::FRAC_PI_2,
            std::f32::consts::PI,
        ),
    ];

    let mut ring = Vec::with_capacity(4 * (steps_per_corner + 1));
    for (center, start_a, end_a) in corners {
        for s in 0..=steps_per_corner {
            let t = (s as f32) / (steps_per_corner as f32);
            let angle = start_a + (end_a - start_a) * t;
            let normal = egui::vec2(angle.cos(), angle.sin());
            ring.push((center + normal * r, normal));
        }
    }
    ring
}

/// Ports Serpantinum's `liquid_glass.frag` optical pipeline to pure `egui::Mesh`:
/// - `LENS_ZOOM = 0.045` center wallpaper magnification through cached Gaussian-blurred backdrop
/// - Snell's-law edge bezel refraction ring (`bezel = clamp(min(w, h) * 0.28, 4.0, 11.0)`)
/// - Clear neutral frosted dark glaze for guaranteed contrast over bright & dark wallpapers.
fn build_serpantinum_refracted_glass_mesh(
    ctx: &Context,
    rect: Rect,
    radius: f32,
    hover_t: f32,
    is_button: bool,
    tint_override: Option<Color32>,
) -> Option<Mesh> {
    let backdrop = active_backdrop_texture(ctx)?;
    if !backdrop.screen_rect.is_positive()
        || !rect.is_positive()
        || rect.width() < 6.0
        || rect.height() < 6.0
    {
        return None;
    }

    let r = radius.clamp(0.5, (rect.width().min(rect.height()) * 0.49).max(0.5));
    let bezel = (rect.width().min(rect.height()) * 0.26).clamp(3.5, 11.0);
    let inner_rect = rect.shrink(bezel);
    if !inner_rect.is_positive() {
        return None;
    }
    let inner_r = (r - bezel).max(0.5);
    let steps = 6usize;

    let outer_ring = build_rounded_perimeter_ring(rect, r, steps);
    let inner_ring = build_rounded_perimeter_ring(inner_rect, inner_r, steps);
    let n = outer_ring.len();
    if n < 4 || inner_ring.len() != n {
        return None;
    }

    let center = rect.center();
    let max_dim = rect.width().max(rect.height()) * 0.5;
    let lens_k = 1.0 - ((max_dim - 180.0) / (420.0 - 180.0)).clamp(0.0, 1.0);
    let lens_zoom = 0.045 * lens_k;

    // Refraction travel distance matching displacement(normal, 1.5, thickness) in liquid_glass.frag
    let refract_px = bezel * (1.25 + 0.18 * hover_t);
    let sw = backdrop.screen_rect.width().max(1.0);
    let sh = backdrop.screen_rect.height().max(1.0);

    // Base frosted neutral multiplier (lets blurred mountains shine while ensuring legible contrast)
    let interior_tint = match tint_override {
        Some(t) => Color32::from_rgb(
            ((190 + (t.r() as u16) * 2 / 5).min(240)) as u8,
            ((194 + (t.g() as u16) * 2 / 5).min(240)) as u8,
            ((202 + (t.b() as u16) * 2 / 5).min(245)) as u8,
        ),
        None => {
            let v = if is_button { 196 } else { 184 };
            Color32::from_rgb(v, v + 3, v + 8)
        }
    };

    let light_dir = egui::vec2(-0.5523, -0.8336);
    let mut mesh = Mesh::with_texture(backdrop.tex_id);

    // Center vertex index 0
    let c_uv = screen_pos_to_uv(center, &backdrop);
    mesh.vertices.push(Vertex {
        pos: center,
        uv: c_uv,
        color: interior_tint,
    });

    // Ring vertices: for each i in 0..n, vertex (1 + 2*i) is outer, (1 + 2*i + 1) is inner
    for i in 0..n {
        let (out_p, norm) = outer_ring[i];
        let (in_p, _) = inner_ring[i];

        // Outer vertex UV: displaced outward/inward along normal in glass bezel
        let facing = (norm.x * light_dir.x + norm.y * light_dir.y).clamp(-1.0, 1.0);
        let wobble = (out_p.x * 0.05 + out_p.y * 0.04).sin() * 0.12;
        let disp_px = egui::vec2(
            norm.x * (refract_px * (1.0 + wobble)),
            norm.y * (refract_px * (1.0 - wobble)),
        );
        let refr_pos = Pos2::new(
            (out_p.x - disp_px.x).clamp(backdrop.screen_rect.left(), backdrop.screen_rect.right()),
            (out_p.y - disp_px.y).clamp(backdrop.screen_rect.top(), backdrop.screen_rect.bottom()),
        );
        let mut out_uv = screen_pos_to_uv(refr_pos, &backdrop);
        // Subtle lens pull toward center on inner edge
        let in_mag_pos = Pos2::new(
            center.x + (in_p.x - center.x) * (1.0 - lens_zoom),
            center.y + (in_p.y - center.y) * (1.0 - lens_zoom),
        );
        let in_uv = screen_pos_to_uv(in_mag_pos, &backdrop);

        // Fresnel edge boost along bezel: lit top edge reflects slightly brighter sky/frost
        let spec_lift = (facing.max(0.0).powf(1.5) * 32.0
            + (-facing).max(0.0).powf(2.0) * 14.0
            + hover_t * 14.0)
            .round() as u16;
        let bezel_col = Color32::from_rgb(
            (interior_tint.r() as u16 + spec_lift).min(248) as u8,
            (interior_tint.g() as u16 + spec_lift).min(248) as u8,
            (interior_tint.b() as u16 + spec_lift + 4).min(252) as u8,
        );
        let uv_eps_x = (0.002 + 1.0 / sw).min(0.49);
        let uv_eps_y = (0.002 + 1.0 / sh).min(0.49);
        out_uv.x = out_uv.x.clamp(uv_eps_x, 1.0 - uv_eps_x);
        out_uv.y = out_uv.y.clamp(uv_eps_y, 1.0 - uv_eps_y);

        mesh.vertices.push(Vertex {
            pos: out_p,
            uv: out_uv,
            color: bezel_col,
        });
        mesh.vertices.push(Vertex {
            pos: in_p,
            uv: in_uv,
            color: interior_tint,
        });
    }

    for i in 0..n {
        let next = (i + 1) % n;
        let o0 = (1 + 2 * i) as u32;
        let i0 = o0 + 1;
        let o1 = (1 + 2 * next) as u32;
        let i1 = o1 + 1;

        // Bezel ring quad (two triangles)
        mesh.add_triangle(o0, o1, i0);
        mesh.add_triangle(o1, i1, i0);
        // Interior triangle fan
        mesh.add_triangle(0, i0, i1);
    }

    Some(mesh)
}

const INVALID_UNIFORM_OFFSET: u32 = u32::MAX;
const SPLIT_COMPARE_STACK_KEY: &str = "mq_glass_split_compare_stack";
const GLASS_PANEL_SCOPE_KEY: &str = "mq_glass_panel_scope_depth";

const ELEM_KIND_PANEL: f32 = 0.0;
const ELEM_KIND_LENS: f32 = 1.0;
const ELEM_KIND_THICK: f32 = 2.0;
const ELEM_KIND_TRANSPARENT_PANEL: f32 = 3.0;

const FLAG_ADAPTIVE_CONTRAST: u32 = 1;
const FLAG_SPLIT_COMPARE: u32 = 2;

/// Pushes a logical-point X divider coordinate for Split Compare (`css_blur` left, real glass right).
pub fn push_split_compare_x(ctx: &Context, split_x_logical: f32) {
    let key = Id::new(SPLIT_COMPARE_STACK_KEY);
    ctx.data_mut(|d| {
        let mut stack = d.get_temp::<Vec<f32>>(key).unwrap_or_default();
        stack.push(split_x_logical);
        d.insert_temp(key, stack);
    });
}

/// Pops the most recent Split Compare divider coordinate from the context stack.
pub fn pop_split_compare_x(ctx: &Context) {
    let key = Id::new(SPLIT_COMPARE_STACK_KEY);
    ctx.data_mut(|d| {
        if let Some(mut stack) = d.get_temp::<Vec<f32>>(key) {
            stack.pop();
            d.insert_temp(key, stack);
        }
    });
}

/// Returns the active Split Compare divider X (logical pts), if any.
pub fn active_split_compare_x(ctx: &Context) -> Option<f32> {
    let key = Id::new(SPLIT_COMPARE_STACK_KEY);
    ctx.data(|d| d.get_temp::<Vec<f32>>(key).and_then(|s| s.last().copied()))
}

/// Enters a glass panel scope so child buttons/pills automatically render as inward-refracting lenses.
pub fn push_glass_panel_scope(ctx: &Context) {
    let key = Id::new(GLASS_PANEL_SCOPE_KEY);
    ctx.data_mut(|d| {
        let depth = d.get_temp::<u32>(key).unwrap_or(0);
        d.insert_temp(key, depth.saturating_add(1));
    });
}

/// Exits the innermost glass panel scope.
pub fn pop_glass_panel_scope(ctx: &Context) {
    let key = Id::new(GLASS_PANEL_SCOPE_KEY);
    ctx.data_mut(|d| {
        let depth = d.get_temp::<u32>(key).unwrap_or(0);
        d.insert_temp(key, depth.saturating_sub(1));
    });
}

/// Returns `true` when currently emitting widgets inside a glass card or modal panel scope.
#[inline]
pub fn is_inside_glass_panel(ctx: &Context) -> bool {
    let key = Id::new(GLASS_PANEL_SCOPE_KEY);
    ctx.data(|d| d.get_temp::<u32>(key).unwrap_or(0) > 0)
}

/// Computes a DX12/Vulkan-safe physical pixel scissor rectangle `[x, y, width, height]`
/// strictly clamped within `[0, screen_size_px[0]] x [0, screen_size_px[1]]`.
///
/// Returns `None` when the window is minimized (`0x0`), `pixels_per_point` is invalid,
/// `clip_rect` contains `NaN` or is empty, or the clamped scissor area has zero width/height.
pub fn clamp_scissor_rect_px(
    clip_rect: Rect,
    pixels_per_point: f32,
    screen_size_px: [u32; 2],
) -> Option<[u32; 4]> {
    let [sw, sh] = screen_size_px;
    if sw == 0 || sh == 0 || !pixels_per_point.is_finite() || pixels_per_point <= 0.0 {
        return None;
    }
    if clip_rect.min.x.is_nan()
        || clip_rect.min.y.is_nan()
        || clip_rect.max.x.is_nan()
        || clip_rect.max.y.is_nan()
        || clip_rect.min.x >= clip_rect.max.x
        || clip_rect.min.y >= clip_rect.max.y
    {
        return None;
    }
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let min_x = ((clip_rect.min.x * pixels_per_point)
        .floor()
        .clamp(0.0, sw_f) as u32)
        .min(sw);
    let min_y = ((clip_rect.min.y * pixels_per_point)
        .floor()
        .clamp(0.0, sh_f) as u32)
        .min(sh);
    let max_x = ((clip_rect.max.x * pixels_per_point).ceil().clamp(0.0, sw_f) as u32).min(sw);
    let max_y = ((clip_rect.max.y * pixels_per_point).ceil().clamp(0.0, sh_f) as u32).min(sh);
    let w = max_x.saturating_sub(min_x);
    let h = max_y.saturating_sub(min_y);
    if w == 0 || h == 0 {
        return None;
    }
    Some([min_x, min_y, w, h])
}

struct GlassFillRegisterCallback {
    fill: SceneFill,
    generation: u64,
}

impl egui_wgpu::CallbackTrait for GlassFillRegisterCallback {
    fn prepare(
        &self,
        _device: &egui_wgpu::wgpu::Device,
        _queue: &egui_wgpu::wgpu::Queue,
        screen_descriptor: &egui_wgpu::ScreenDescriptor,
        _egui_encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        if screen_descriptor.size_in_pixels[0] == 0 || screen_descriptor.size_in_pixels[1] == 0 {
            return Vec::new();
        }
        if let Some(resources) = callback_resources.get_mut::<LiquidGlassGpuResources>() {
            resources.begin_frame_if_needed(self.generation);
            resources.push_scene_fill(self.fill);
        }
        Vec::new()
    }

    fn finish_prepare(
        &self,
        device: &egui_wgpu::wgpu::Device,
        queue: &egui_wgpu::wgpu::Queue,
        _egui_encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        if let Some(resources) = callback_resources.get_mut::<LiquidGlassGpuResources>() {
            resources.flush_frame_buffers(device, queue);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        _render_pass: &mut egui_wgpu::wgpu::RenderPass<'static>,
        _callback_resources: &egui_wgpu::CallbackResources,
    ) {
        // Registration-only callback: visible pill is painted with egui Shape::Rect,
        // while SceneFill makes it visible to Lens & Thick glass refraction.
    }
}

struct LiquidGlassElementCallback {
    stage: Option<Arc<ActiveGlassStage>>,
    uniforms: GlassElementUniforms,
    glass_cfg: LiquidGlassConfig,
    split_x_px: Option<f32>,
    is_bright: bool,
    generation: u64,
    slot_offset: AtomicU32,
}

impl egui_wgpu::CallbackTrait for LiquidGlassElementCallback {
    fn prepare(
        &self,
        device: &egui_wgpu::wgpu::Device,
        queue: &egui_wgpu::wgpu::Queue,
        screen_descriptor: &egui_wgpu::ScreenDescriptor,
        egui_encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        if screen_descriptor.size_in_pixels[0] == 0 || screen_descriptor.size_in_pixels[1] == 0 {
            self.slot_offset
                .store(INVALID_UNIFORM_OFFSET, Ordering::Relaxed);
            return Vec::new();
        }
        let Some(resources) = callback_resources.get_mut::<LiquidGlassGpuResources>() else {
            self.slot_offset
                .store(INVALID_UNIFORM_OFFSET, Ordering::Relaxed);
            return Vec::new();
        };
        resources.begin_frame_if_needed(self.generation);
        let dpr = if screen_descriptor.pixels_per_point.is_finite()
            && screen_descriptor.pixels_per_point > 0.0
        {
            screen_descriptor.pixels_per_point
        } else {
            1.0
        };
        if let Some(ref stage) = self.stage {
            resources.sync_stage_backdrop(
                device,
                queue,
                egui_encoder,
                stage,
                screen_descriptor.size_in_pixels,
                dpr,
            );
        } else {
            resources.update_scene_header(
                screen_descriptor.size_in_pixels,
                dpr,
                0.0,
                &self.glass_cfg,
                self.is_bright,
            );
        }
        if let Some(split_x) = self.split_x_px {
            resources.set_scene_split_x(split_x);
        }
        // Only Panel elements (elem_kind == 0) register into SceneData::panels.
        // Lenses, Thick slabs, and Transparent panels must not register themselves.
        if self.uniforms.meta[0] < 0.5 {
            resources.push_scene_panel(ScenePanel {
                rect_center_half: self.uniforms.rect_center_half,
                params: self.uniforms.params,
                tint: self.uniforms.tint,
            });
        }
        let offset = resources.push_element_uniforms(&self.uniforms);
        self.slot_offset.store(offset, Ordering::Relaxed);
        Vec::new()
    }

    fn finish_prepare(
        &self,
        device: &egui_wgpu::wgpu::Device,
        queue: &egui_wgpu::wgpu::Queue,
        _egui_encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        callback_resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        if let Some(resources) = callback_resources.get_mut::<LiquidGlassGpuResources>() {
            resources.flush_frame_buffers(device, queue);
        }
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        render_pass: &mut egui_wgpu::wgpu::RenderPass<'static>,
        callback_resources: &egui_wgpu::CallbackResources,
    ) {
        let Some(resources) = callback_resources.get::<LiquidGlassGpuResources>() else {
            return;
        };
        let Some([sx, sy, sw, sh]) =
            clamp_scissor_rect_px(info.clip_rect, info.pixels_per_point, info.screen_size_px)
        else {
            return;
        };
        let offset = self.slot_offset.load(Ordering::Relaxed);
        if offset == INVALID_UNIFORM_OFFSET || !resources.is_valid_uniform_offset(offset) {
            return;
        }
        render_pass.set_viewport(
            0.0,
            0.0,
            info.screen_size_px[0] as f32,
            info.screen_size_px[1] as f32,
            0.0,
            1.0,
        );
        render_pass.set_scissor_rect(sx, sy, sw, sh);
        render_pass.set_pipeline(resources.glass_pipeline());
        render_pass.set_bind_group(0, resources.glass_bind_group(), &[offset]);
        render_pass.draw(0..6, 0..1);
    }
}

#[inline]
fn color_to_norm_rgba(c: Color32) -> [f32; 4] {
    [
        c.r() as f32 / 255.0,
        c.g() as f32 / 255.0,
        c.b() as f32 / 255.0,
        c.a() as f32 / 255.0,
    ]
}

#[inline]
fn is_rect_valid_and_finite(rect: Rect) -> bool {
    rect.is_positive()
        && rect.min.x.is_finite()
        && rect.min.y.is_finite()
        && rect.max.x.is_finite()
        && rect.max.y.is_finite()
}

#[inline]
fn safe_ppp(ctx: &Context) -> f32 {
    let raw = ctx.pixels_per_point();
    if raw.is_finite() {
        raw.clamp(0.5, 8.0)
    } else {
        1.0
    }
}

#[inline]
fn is_circular_icon(rect: Rect, radius_pt: f32) -> bool {
    let min_side = rect.width().min(rect.height());
    (rect.width() - rect.height()).abs() <= 2.0 && radius_pt >= min_side * 0.42
}

struct PreparedElement {
    stage: Option<Arc<ActiveGlassStage>>,
    uniforms: GlassElementUniforms,
    glass_cfg: LiquidGlassConfig,
    split_x_px: Option<f32>,
    is_bright: bool,
    generation: u64,
    callback_rect: Rect,
}

#[allow(clippy::too_many_arguments)]
fn compute_element_uniforms(
    ctx: &Context,
    rect: Rect,
    radius_pt: f32,
    refract_pt: f32,
    bezel_pt: f32,
    mag_or_frost: f32,
    tint_rgba: [f32; 4],
    elem_kind: f32,
    shadow: bool,
    hover_t: f32,
    tilt_rad: [f32; 2],
    tap_local_pt: [f32; 2],
    tap_age: f32,
    tap_strength: f32,
    spec_scale: f32,
    style: &ThemeStyleParams,
) -> Option<PreparedElement> {
    if !ctx.screen_rect().is_positive() || !is_rect_valid_and_finite(rect) {
        return None;
    }
    let ppp = safe_ppp(ctx);
    let (xform, opacity) = crate::animation::current_visual_transform(ctx);
    let scale = if xform.scaling.is_finite() && xform.scaling > 0.0 {
        xform.scaling
    } else {
        1.0
    };
    let rect = xform * rect;
    if !is_rect_valid_and_finite(rect) {
        return None;
    }
    let op = if opacity.is_finite() {
        opacity.clamp(0.01, 1.0)
    } else {
        1.0
    };

    let stage_opt = active_glass_stage(ctx)
        .filter(|s| s.has_backdrop)
        .map(Arc::new);
    let has_stage = stage_opt.is_some();
    let eff_kind = if has_stage {
        elem_kind
    } else {
        // Without a stage backdrop (Transparent / Solid / missing CustomImage), never sample stale tex_bg.
        ELEM_KIND_TRANSPARENT_PANEL
    };

    let half_px = [
        (rect.width() * 0.5 * ppp).max(0.5),
        (rect.height() * 0.5 * ppp).max(0.5),
    ];
    let center_px = [rect.center().x * ppp, rect.center().y * ppp];
    let hmin_px = half_px[0].min(half_px[1]);
    let radius_px = if radius_pt.is_finite() {
        (radius_pt * scale * ppp).clamp(0.0, hmin_px)
    } else {
        0.0
    };
    let refract_px = if refract_pt.is_finite() {
        (refract_pt * scale * ppp).max(0.0)
    } else {
        0.0
    };
    let bezel_px = if bezel_pt.is_finite() {
        (bezel_pt * scale * ppp).max(0.0)
    } else {
        0.0
    };
    let z_param = if mag_or_frost.is_finite() {
        mag_or_frost
    } else if (elem_kind - ELEM_KIND_LENS).abs() < 0.25
        || (elem_kind - ELEM_KIND_THICK).abs() < 0.25
    {
        1.12
    } else {
        0.0
    };

    let is_bright = stage_opt
        .as_ref()
        .map_or(style.liquid_glass.backdrop.is_bright(), |s| s.is_bright);
    let glass_cfg = stage_opt
        .as_ref()
        .map_or(style.liquid_glass, |s| s.glass_cfg);
    let generation = stage_opt
        .as_ref()
        .map_or_else(|| ctx.cumulative_pass_nr(), |s| s.generation);

    let split_x_px = active_split_compare_x(ctx).map(|sx| {
        if !sx.is_finite() {
            if sx.is_sign_positive() {
                1.0e6
            } else {
                -1.0e6
            }
        } else {
            sx * ppp
        }
    });

    let mut flags = 0_u32;
    if is_bright {
        flags |= FLAG_ADAPTIVE_CONTRAST;
    }
    if split_x_px.is_some() {
        flags |= FLAG_SPLIT_COMPARE;
    }

    let pad_pt = if (eff_kind - ELEM_KIND_THICK).abs() < 0.25 {
        rect.width().max(rect.height()) * 0.25 + 48.0
    } else if shadow {
        if (eff_kind - ELEM_KIND_LENS).abs() < 0.25 {
            22.0
        } else {
            48.0
        }
    } else {
        4.0
    };
    let callback_rect = rect.expand(pad_pt);
    if !is_rect_valid_and_finite(callback_rect) {
        return None;
    }

    let uniforms = GlassElementUniforms {
        rect_center_half: [center_px[0], center_px[1], half_px[0], half_px[1]],
        params: [refract_px, bezel_px, z_param, radius_px],
        tint: [
            tint_rgba[0].clamp(0.0, 1.0),
            tint_rgba[1].clamp(0.0, 1.0),
            tint_rgba[2].clamp(0.0, 1.0),
            tint_rgba[3].clamp(0.0, 1.0),
        ],
        thick_tilt_tap: [
            tilt_rad[0],
            tilt_rad[1],
            tap_local_pt[0] * scale * ppp,
            tap_local_pt[1] * scale * ppp,
        ],
        state: [
            tap_age.max(0.0),
            tap_strength.clamp(0.0, 1.0),
            if hover_t.is_finite() {
                hover_t.clamp(0.0, 1.0)
            } else {
                0.0
            },
            op,
        ],
        meta: [
            eff_kind,
            if shadow { 1.0 } else { 0.0 },
            flags as f32,
            if spec_scale.is_finite() {
                spec_scale.max(0.0)
            } else {
                1.0
            },
        ],
    };

    Some(PreparedElement {
        stage: stage_opt,
        uniforms,
        glass_cfg,
        split_x_px,
        is_bright,
        generation,
        callback_rect,
    })
}

fn push_gpu_element_shape(prepared: PreparedElement, out: &mut Vec<Shape>) {
    out.push(Shape::Callback(egui_wgpu::Callback::new_paint_callback(
        prepared.callback_rect,
        LiquidGlassElementCallback {
            stage: prepared.stage,
            uniforms: prepared.uniforms,
            glass_cfg: prepared.glass_cfg,
            split_x_px: prepared.split_x_px,
            is_bright: prepared.is_bright,
            generation: prepared.generation,
            slot_offset: AtomicU32::new(INVALID_UNIFORM_OFFSET),
        },
    )));
}

/// Paints a flat pill shape both onto the UI and into `SceneData::fills` so lenses & thick glass
/// refract toggle tracks, slider tracks, and recessed input wells.
pub fn paint_glass_fill_pill(ctx: &Context, painter: &Painter, rect: Rect, color: Color32) {
    if !is_rect_valid_and_finite(rect) {
        return;
    }
    let min_side = rect.width().min(rect.height());
    let cr = CornerRadius::same((min_side * 0.5).round().clamp(0.0, 255.0) as u8);
    painter.rect_filled(rect, cr, color);

    if !is_wgpu_glass_available(ctx)
        || !ctx.screen_rect().is_positive()
        || !active_glass_stage(ctx).is_some_and(|s| s.has_backdrop)
    {
        return;
    }
    let ppp = safe_ppp(ctx);
    let (xform, opacity) = crate::animation::current_visual_transform(ctx);
    let tr = xform * rect;
    if !is_rect_valid_and_finite(tr) {
        return;
    }
    let op = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let rgba = color_to_norm_rgba(color);
    let fill = SceneFill {
        rect_center_half: [
            tr.center().x * ppp,
            tr.center().y * ppp,
            (tr.width() * 0.5 * ppp).max(0.5),
            (tr.height() * 0.5 * ppp).max(0.5),
        ],
        color: [rgba[0], rgba[1], rgba[2], (rgba[3] * op).clamp(0.0, 1.0)],
    };
    let generation =
        active_glass_stage(ctx).map_or_else(|| ctx.cumulative_pass_nr(), |s| s.generation);
    painter.add(Shape::Callback(egui_wgpu::Callback::new_paint_callback(
        tr,
        GlassFillRegisterCallback { fill, generation },
    )));
}

/// Collects inward-refracting **Glass Lens** shapes into `out` (magnifier seeing bg + panels + fills).
#[allow(clippy::too_many_arguments)]
pub fn collect_glass_lens_shapes(
    ctx: &Context,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    tint: Color32,
    refract_pt: f32,
    bezel_pt: f32,
    mag: f32,
    out: &mut Vec<Shape>,
) {
    if !is_rect_valid_and_finite(rect) || !ctx.screen_rect().is_positive() {
        return;
    }
    let r = (radius.nw as f32)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);

    if is_wgpu_glass_available(ctx) {
        let tint_rgba = color_to_norm_rgba(tint);
        if let Some(prepared) = compute_element_uniforms(
            ctx,
            rect,
            r,
            refract_pt,
            bezel_pt,
            mag,
            tint_rgba,
            ELEM_KIND_LENS,
            true,
            0.0,
            [0.0, 0.0],
            [0.0, 0.0],
            0.0,
            0.0,
            1.0,
            style,
        ) {
            push_gpu_element_shape(prepared, out);
        }
        return;
    }

    // OpenGL / glow fallback: soft drop shadow + translucent lens fill + inner top-left specular dot.
    let cr = CornerRadius::same(r.round().clamp(0.0, 255.0) as u8);
    out.push(Shape::rect_filled(
        rect.translate(egui::vec2(0.0, 2.0)),
        cr,
        Color32::from_black_alpha(44),
    ));
    let lens_a = ((tint.a() as f32 / 255.0) * 0.85).clamp(0.18, 0.82);
    out.push(Shape::rect_filled(
        rect,
        cr,
        with_alpha(blend_color(tint, Color32::WHITE, 0.25), lens_a),
    ));
    let spec_pos = Pos2::new(
        rect.center().x - rect.width() * 0.19,
        rect.center().y - rect.height() * 0.21,
    );
    let spec_r = (rect.width().min(rect.height()) * 0.18).max(1.5);
    out.push(Shape::circle_filled(
        spec_pos,
        spec_r,
        Color32::from_rgba_unmultiplied(255, 255, 255, 62),
    ));
    collect_refractive_gradient_border_shapes(
        rect,
        r,
        style.refraction_top_left,
        style.refraction_bottom_right,
        Color32::WHITE,
        None,
        style.specular_radius_button,
        0.35,
        out,
    );
}

/// Paints an inward-refracting **Glass Lens** directly onto `painter`.
#[allow(clippy::too_many_arguments)]
pub fn paint_glass_lens(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    tint: Color32,
    refract_pt: f32,
    bezel_pt: f32,
    mag: f32,
) {
    let mut shapes = Vec::new();
    collect_glass_lens_shapes(
        ctx,
        rect,
        radius,
        style,
        tint,
        refract_pt,
        bezel_pt,
        mag,
        &mut shapes,
    );
    for shape in shapes {
        painter.add(shape);
    }
}

/// Paints an outward-refracting **Glass Panel** with explicit refraction, bezel, frost LOD, tint, and shadow.
#[allow(clippy::too_many_arguments)]
pub fn paint_glass_panel_ex(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    tint: Color32,
    refract_pt: f32,
    bezel_pt: f32,
    frost_lod: f32,
    hover_t: f32,
    shadow: bool,
) {
    if !is_rect_valid_and_finite(rect) || !ctx.screen_rect().is_positive() {
        return;
    }
    let hover_t = hover_t.clamp(0.0, 1.0);
    let r = (radius.nw as f32)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);

    if is_wgpu_glass_available(ctx) {
        let tint_rgba = color_to_norm_rgba(tint);
        if let Some(prepared) = compute_element_uniforms(
            ctx,
            rect,
            r,
            refract_pt,
            bezel_pt,
            frost_lod,
            tint_rgba,
            ELEM_KIND_PANEL,
            shadow,
            hover_t,
            [0.0, 0.0],
            [0.0, 0.0],
            0.0,
            0.0,
            1.0,
            style,
        ) {
            let mut shapes = Vec::with_capacity(1);
            push_gpu_element_shape(prepared, &mut shapes);
            for shape in shapes {
                painter.add(shape);
            }
        }
        return;
    }

    // OpenGL / glow fallback
    let cr = CornerRadius::same(r.round().clamp(0.0, 255.0) as u8);
    if shadow && rect.height() >= 18.0 {
        painter.rect_filled(
            rect.translate(egui::vec2(0.0, 4.0)).expand(1.5),
            CornerRadius::same((r + 2.0).round().clamp(1.0, 255.0) as u8),
            Color32::from_black_alpha(42),
        );
    }
    if let Some(mesh) =
        build_serpantinum_refracted_glass_mesh(ctx, rect, r, hover_t, false, Some(tint))
    {
        painter.add(Shape::Mesh(mesh.into()));
    }
    let fallback_a = ((tint.a() as f32 / 255.0) + 0.05 * hover_t).clamp(0.16, 0.90);
    painter.rect_filled(rect, cr, with_alpha(tint, fallback_a));
    if style.inner_sheen_alpha > 0 && rect.height() > 14.0 && rect.width() > 16.0 {
        let sheen_h = (rect.height() * 0.22).clamp(4.0, 14.0);
        let sheen_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
            Pos2::new(
                rect.right() - 1.0,
                (rect.top() + sheen_h).min(rect.bottom() - 1.5),
            ),
        );
        if let Some(mesh) = build_vertical_rounded_fade_mesh(
            sheen_rect,
            r,
            Color32::from_rgba_unmultiplied(255, 255, 255, style.inner_sheen_alpha),
            Color32::from_rgba_unmultiplied(255, 255, 255, 0),
        ) {
            painter.add(Shape::Mesh(mesh.into()));
        }
    }
    paint_refractive_gradient_border(
        painter,
        rect,
        r,
        style.refraction_top_left,
        style.refraction_bottom_right,
        Color32::WHITE,
        smoothed_pointer_pos(ctx),
        style.specular_radius_card,
        hover_t,
    );
}

#[derive(Clone, Copy, Debug)]
struct ThickGlassState {
    rx: f32,
    ry: f32,
    vx: f32,
    vy: f32,
    tap_time: f64,
    tap_local_pt: [f32; 2],
}

impl Default for ThickGlassState {
    fn default() -> Self {
        Self {
            rx: 0.0,
            ry: 0.0,
            vx: 0.0,
            vy: 0.0,
            tap_time: -1.0e9,
            tap_local_pt: [0.0, 0.0],
        }
    }
}

/// Paints a per-pixel 3D ray-traced **Thick Glass** slab with interactive pointer tilt,
/// spring settle (stiffness 170, damping 13), Snell dispersion, TIR mirror rim, and tap ripples.
#[allow(clippy::too_many_arguments)]
pub fn paint_thick_glass_slab(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    tint: Color32,
    mag: f32,
    max_tilt_deg: f32,
    tap_id: Id,
    allow_ripple: bool,
) {
    if !is_rect_valid_and_finite(rect) || !ctx.screen_rect().is_positive() {
        return;
    }
    let reduced = crate::animation::animations_disabled(ctx);
    let now = ctx.input(|i| i.time);
    let dt = crate::animation::frame_dt(ctx);
    let state_key = tap_id.with("mq_thick_glass_state");
    let mut state = ctx
        .data(|d| d.get_temp::<ThickGlassState>(state_key))
        .unwrap_or_default();

    let max_rad = if max_tilt_deg.is_finite() {
        max_tilt_deg.clamp(0.0, 45.0).to_radians()
    } else {
        0.0
    };
    let (mut gx, mut gy) = (0.0_f32, 0.0_f32);
    if max_rad > 0.0 {
        if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
            let dx = (pos.x - rect.center().x) / (rect.width() * 0.5).max(1.0);
            let dy = (pos.y - rect.center().y) / (rect.height() * 0.5).max(1.0);
            if dx.abs() < 1.6 && dy.abs() < 1.6 {
                gx = dy.clamp(-1.0, 1.0) * max_rad;
                gy = dx.clamp(-1.0, 1.0) * max_rad;
            }
        }
    }

    if reduced {
        state.rx = gx;
        state.ry = gy;
        state.vx = 0.0;
        state.vy = 0.0;
    } else {
        let sub_dt = dt.clamp(1.0 / 480.0, 0.05) * 0.25;
        for _ in 0..4 {
            state.vx += ((gx - state.rx) * 170.0 - state.vx * 13.0) * sub_dt;
            state.rx += state.vx * sub_dt;
            state.vy += ((gy - state.ry) * 170.0 - state.vy * 13.0) * sub_dt;
            state.ry += state.vy * sub_dt;
        }
        if (gx - state.rx).abs() > 0.001
            || (gy - state.ry).abs() > 0.001
            || state.vx.abs() > 0.005
            || state.vy.abs() > 0.005
        {
            crate::animation::mark_animation_active(ctx);
        }
    }

    if allow_ripple && !reduced {
        let pressed_pos = ctx.input(|i| {
            if i.pointer.primary_pressed() {
                i.pointer.interact_pos().or(i.pointer.hover_pos())
            } else {
                None
            }
        });
        if let Some(pos) = pressed_pos.filter(|p| rect.contains(*p)) {
            state.tap_time = now;
            state.tap_local_pt = [pos.x - rect.center().x, pos.y - rect.center().y];
        }
    }

    let tap_age = (now - state.tap_time).max(0.0) as f32;
    let tap_strength = if allow_ripple && !reduced && state.tap_time > -1.0e8 && tap_age < 4.0 {
        crate::animation::mark_animation_active(ctx);
        1.0
    } else {
        0.0
    };

    ctx.data_mut(|d| {
        d.insert_temp(state_key, state);
    });

    let hmin_pt = rect.width().min(rect.height()) * 0.5;
    let r = (radius.nw as f32).min(hmin_pt);
    let eff_mag = if mag.is_finite() && mag > 0.0 {
        mag
    } else {
        1.35
    };

    if is_wgpu_glass_available(ctx) {
        let tint_rgba = color_to_norm_rgba(tint);
        if let Some(prepared) = compute_element_uniforms(
            ctx,
            rect,
            r,
            hmin_pt * 0.5,
            hmin_pt * 0.28,
            eff_mag,
            tint_rgba,
            ELEM_KIND_THICK,
            true,
            0.0,
            [state.rx, state.ry],
            state.tap_local_pt,
            tap_age,
            tap_strength,
            1.0,
            style,
        ) {
            let mut shapes = Vec::with_capacity(1);
            push_gpu_element_shape(prepared, &mut shapes);
            for shape in shapes {
                painter.add(shape);
            }
        }
        return;
    }

    // OpenGL / glow fallback: glossy thick pill approximation
    let cr = CornerRadius::same(r.round().clamp(0.0, 255.0) as u8);
    painter.rect_filled(
        rect.translate(egui::vec2(0.0, 5.0)).expand(2.0),
        CornerRadius::same((r + 2.0).round().clamp(1.0, 255.0) as u8),
        Color32::from_black_alpha(64),
    );
    let body_a = (tint.a() as f32 / 255.0).max(0.24).clamp(0.24, 0.72);
    painter.rect_filled(
        rect,
        cr,
        with_alpha(blend_color(tint, Color32::WHITE, 0.14), body_a),
    );
    paint_refractive_gradient_border(
        painter,
        rect,
        r,
        Color32::from_rgba_unmultiplied(255, 255, 255, 168),
        Color32::from_rgba_unmultiplied(180, 220, 255, 96),
        Color32::WHITE,
        smoothed_pointer_pos(ctx),
        style.specular_radius_card,
        0.55,
    );
}

/// Collects Liquid Glass shapes (`egui_wgpu::CallbackTrait` on wgpu, or translucent `Mesh` + bevel
/// border on `glow`/CPU fallback) strictly beneath child content.
#[allow(clippy::too_many_arguments)]
pub fn collect_glass_underlay_shapes(
    ctx: &Context,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    _tokens: &Tokens,
    hover_t: f32,
    is_button: bool,
    out: &mut Vec<Shape>,
) {
    if !is_rect_valid_and_finite(rect)
        || !ctx.screen_rect().is_positive()
        || !style.refraction_border
    {
        return;
    }

    let hover_t = hover_t.clamp(0.0, 1.0);
    let r = (radius.nw as f32)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);

    if is_wgpu_glass_available(ctx) {
        let has_stage = active_glass_stage(ctx).is_some_and(|s| s.has_backdrop);
        let is_bright = active_glass_stage(ctx)
            .map_or(style.liquid_glass.backdrop.is_bright(), |s| s.is_bright);
        if is_button && is_inside_glass_panel(ctx) && has_stage {
            let is_small = rect.height() <= 32.0;
            let (lens_refract, lens_bezel, lens_mag) = if is_small {
                (7.0, 8.0, 1.06)
            } else {
                (11.0, 13.0, 1.12)
            };
            let base_a = if is_bright { 0.40 } else { 0.28 };
            let tint = [
                12.0 / 255.0,
                14.0 / 255.0,
                20.0 / 255.0,
                (base_a + 0.08 * hover_t).clamp(0.18, 0.58),
            ];
            if let Some(prepared) = compute_element_uniforms(
                ctx,
                rect,
                r,
                lens_refract,
                lens_bezel,
                lens_mag,
                tint,
                ELEM_KIND_LENS,
                true,
                hover_t,
                [0.0, 0.0],
                [0.0, 0.0],
                0.0,
                0.0,
                1.0,
                style,
            ) {
                push_gpu_element_shape(prepared, out);
            }
            return;
        }

        let (refract_pt, bezel_pt, tint, shadow) = if is_button && is_circular_icon(rect, r) {
            (
                r,
                r,
                [
                    12.0 / 255.0,
                    14.0 / 255.0,
                    18.0 / 255.0,
                    ((if is_bright { 0.36 } else { 0.22 }) + 0.08 * hover_t).clamp(0.16, 0.56),
                ],
                false,
            )
        } else if is_button {
            (
                22.0,
                20.0,
                [
                    14.0 / 255.0,
                    16.0 / 255.0,
                    22.0 / 255.0,
                    if has_stage {
                        ((if is_bright { 0.42 } else { 0.30 }) + 0.08 * hover_t).clamp(0.18, 0.62)
                    } else {
                        (style.surface_alpha + 0.14 + 0.08 * hover_t).clamp(0.32, 0.84)
                    },
                ],
                false,
            )
        } else {
            (
                38.0,
                32.0,
                [
                    8.0 / 255.0,
                    10.0 / 255.0,
                    12.0 / 255.0,
                    if has_stage {
                        let min_a = if is_bright { 0.38 } else { 0.18 };
                        (style.surface_alpha.max(min_a) + 0.04 * hover_t).clamp(0.14, 0.82)
                    } else {
                        (style.surface_alpha + 0.06 + 0.05 * hover_t).clamp(0.24, 0.80)
                    },
                ],
                true,
            )
        };

        if let Some(prepared) = compute_element_uniforms(
            ctx,
            rect,
            r,
            refract_pt,
            bezel_pt,
            0.0,
            tint,
            ELEM_KIND_PANEL,
            shadow,
            hover_t,
            [0.0, 0.0],
            [0.0, 0.0],
            0.0,
            0.0,
            1.0,
            style,
        ) {
            push_gpu_element_shape(prepared, out);
        }
        return;
    }

    let cr = CornerRadius::same(r.round().clamp(0.0, 255.0) as u8);

    // Fallback (OpenGL / glow / unit tests): subtle drop shadow
    if rect.height() >= 18.0 {
        out.push(Shape::rect_stroke(
            rect.translate(egui::vec2(0.0, 1.5)).expand(1.0),
            CornerRadius::same((r + 1.0).round().clamp(1.0, 34.0) as u8),
            Stroke::new(
                2.0_f32,
                Color32::from_black_alpha(if is_button { 24 } else { 32 }),
            ),
            StrokeKind::Outside,
        ));
    }

    if let Some(glass_mesh) =
        build_serpantinum_refracted_glass_mesh(ctx, rect, r, hover_t, is_button, None)
    {
        out.push(Shape::Mesh(glass_mesh.into()));
        let veil_a = if is_button {
            (72.0 + 18.0 * hover_t).round() as u8
        } else {
            (64.0 + 16.0 * hover_t).round() as u8
        };
        out.push(Shape::rect_filled(
            rect.shrink(0.5),
            cr,
            Color32::from_rgba_unmultiplied(16, 18, 24, veil_a),
        ));
    } else {
        let fallback_a =
            ((style.surface_alpha + if is_button { 0.14 } else { 0.06 } + 0.06 * hover_t)
                .clamp(0.24, 0.82)
                * 255.0)
                .round() as u8;
        out.push(Shape::rect_filled(
            rect.shrink(0.5),
            cr,
            Color32::from_rgba_unmultiplied(22, 26, 36, fallback_a),
        ));
    }

    if style.inner_sheen_alpha > 0 && rect.height() > 14.0 && rect.width() > 16.0 {
        let sheen_h = (rect.height() * 0.22).clamp(4.0, 14.0);
        let sheen_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.top() + 1.0),
            Pos2::new(
                rect.right() - 1.0,
                (rect.top() + sheen_h).min(rect.bottom() - 1.5),
            ),
        );
        let sheen_a = ((style.inner_sheen_alpha as f32) * (1.0 + 0.35 * hover_t)).round() as u8;
        if let Some(mesh) = build_vertical_rounded_fade_mesh(
            sheen_rect,
            r,
            Color32::from_rgba_unmultiplied(255, 255, 255, sheen_a),
            Color32::from_rgba_unmultiplied(255, 255, 255, 0),
        ) {
            out.push(Shape::Mesh(mesh.into()));
        }
    }
}

/// Paints Liquid Glass surface (`PaintCallback` in WGSL on wgpu, or `Mesh` border fallback on `glow`).
#[allow(clippy::too_many_arguments)]
pub fn paint_glass_surface_overlay(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    tokens: &Tokens,
    hover_t: f32,
    is_button: bool,
) {
    if !is_rect_valid_and_finite(rect)
        || !ctx.screen_rect().is_positive()
        || !style.refraction_border
    {
        return;
    }

    let hover_t = hover_t.clamp(0.0, 1.0);
    let mut shapes = Vec::new();
    collect_glass_underlay_shapes(
        ctx,
        rect,
        radius,
        style,
        tokens,
        hover_t,
        is_button,
        &mut shapes,
    );
    for shape in shapes {
        painter.add(shape);
    }

    if !is_wgpu_glass_available(ctx) {
        let r = (radius.nw as f32)
            .min(rect.width() * 0.5)
            .min(rect.height() * 0.5);
        paint_refractive_gradient_border(
            painter,
            rect,
            r,
            style.refraction_top_left,
            style.refraction_bottom_right,
            tokens.accent,
            smoothed_pointer_pos(ctx),
            if is_button {
                style.specular_radius_button
            } else {
                style.specular_radius_card
            },
            hover_t,
        );
    }
}

/// Collects tinted Liquid Glass shapes (`PaintCallback` on wgpu, or `Mesh` fallback on `glow`)
/// into `out` so callers can also assign them into a pre-allocated [`Shape::Noop`] slot.
#[allow(clippy::too_many_arguments)]
pub fn collect_tinted_glass_pill_shapes(
    ctx: &Context,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    tokens: &Tokens,
    tint: Color32,
    hover_t: f32,
    out: &mut Vec<Shape>,
) {
    if !is_rect_valid_and_finite(rect)
        || !ctx.screen_rect().is_positive()
        || !style.refraction_border
    {
        return;
    }
    let hover_t = hover_t.clamp(0.0, 1.0);
    let r = (radius.nw as f32)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);

    if is_wgpu_glass_available(ctx) {
        let has_stage = active_glass_stage(ctx).is_some_and(|s| s.has_backdrop);
        let pill_alpha = if tint.a() < 250 {
            (tint.a() as f32 / 255.0 + 0.05 * hover_t).clamp(0.04, 0.88)
        } else if has_stage {
            (0.40 + 0.08 * hover_t).clamp(0.32, 0.56)
        } else {
            (style.surface_alpha + 0.16 + 0.09 * hover_t).clamp(0.36, 0.84)
        };
        let tint_norm = [
            tint.r() as f32 / 255.0,
            tint.g() as f32 / 255.0,
            tint.b() as f32 / 255.0,
            pill_alpha,
        ];
        if is_inside_glass_panel(ctx) && has_stage {
            if let Some(prepared) = compute_element_uniforms(
                ctx,
                rect,
                r,
                12.0,
                14.0,
                1.12,
                tint_norm,
                ELEM_KIND_LENS,
                true,
                hover_t,
                [0.0, 0.0],
                [0.0, 0.0],
                0.0,
                0.0,
                1.0,
                style,
            ) {
                push_gpu_element_shape(prepared, out);
            }
            return;
        }
        let (refract_pt, bezel_pt) = if is_circular_icon(rect, r) {
            (r, r)
        } else {
            (22.0, 20.0)
        };
        if let Some(prepared) = compute_element_uniforms(
            ctx,
            rect,
            r,
            refract_pt,
            bezel_pt,
            0.0,
            tint_norm,
            ELEM_KIND_PANEL,
            false,
            hover_t,
            [0.0, 0.0],
            [0.0, 0.0],
            0.0,
            0.0,
            1.0,
            style,
        ) {
            push_gpu_element_shape(prepared, out);
        }
        return;
    }

    let has_mesh = if let Some(mesh) =
        build_serpantinum_refracted_glass_mesh(ctx, rect, r, hover_t, true, Some(tint))
    {
        out.push(Shape::Mesh(mesh.into()));
        true
    } else {
        false
    };
    let fill_a = if has_mesh {
        64
    } else {
        ((style.surface_alpha + 0.14 + 0.08 * hover_t).clamp(0.34, 0.82) * 255.0).round() as u8
    };
    out.push(Shape::rect_filled(
        rect.shrink(0.5),
        CornerRadius::same(r.round().clamp(0.0, 255.0) as u8),
        Color32::from_rgba_unmultiplied(tint.r(), tint.g(), tint.b(), fill_a),
    ));
    collect_refractive_gradient_border_shapes(
        rect,
        r,
        style.refraction_top_left,
        style.refraction_bottom_right,
        tokens.accent,
        smoothed_pointer_pos(ctx),
        style.specular_radius_button,
        hover_t,
        out,
    );
}

/// Paints a tinted variant of Liquid Glass for active navigation rows, segmented controls, and
/// primary action buttons (via WGSL `PaintCallback` on wgpu, or `Mesh` fallback on `glow`).
#[allow(clippy::too_many_arguments)]
pub fn paint_tinted_glass_pill(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    radius: CornerRadius,
    style: &ThemeStyleParams,
    tokens: &Tokens,
    tint: Color32,
    hover_t: f32,
) {
    let mut shapes = Vec::new();
    collect_tinted_glass_pill_shapes(ctx, rect, radius, style, tokens, tint, hover_t, &mut shapes);
    for shape in shapes {
        painter.add(shape);
    }
}

/// Renders a subtle Serpantinum selection highlight border around selected items without loud rings.
pub fn paint_liquid_glass_selection_halo(
    painter: &Painter,
    rect: Rect,
    radius: CornerRadius,
    accent: Color32,
) {
    if !rect.is_positive() {
        return;
    }
    let r = radius.nw;
    painter.rect_stroke(
        rect.expand(1.0),
        CornerRadius::same(r.saturating_add(1)),
        Stroke::new(
            1.25_f32,
            with_alpha(blend_color(Color32::WHITE, accent, 0.5), 0.55),
        ),
        StrokeKind::Outside,
    );
}

/// Renders the refracting left sidebar dock (soft WGSL specular rim on wgpu, hairline on glow).
pub fn paint_sidebar_glass_dock(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    style: &ThemeStyleParams,
    tokens: &Tokens,
) {
    if !is_rect_valid_and_finite(rect)
        || !ctx.screen_rect().is_positive()
        || !style.refraction_border
    {
        return;
    }

    if is_wgpu_glass_available(ctx) {
        let alpha = if active_glass_stage(ctx).is_some_and(|s| s.has_backdrop) {
            (style.sidebar_alpha * 0.72).clamp(0.22, 0.56)
        } else {
            (style.sidebar_alpha * 0.82).clamp(0.24, 0.72)
        };
        let tint = with_alpha(Color32::from_rgb(8, 10, 12), alpha);
        paint_glass_panel_ex(
            ctx,
            painter,
            rect,
            CornerRadius::ZERO,
            style,
            tint,
            28.0,
            22.0,
            0.8,
            0.0,
            false,
        );
        return;
    } else if let Some(backdrop) = active_backdrop_texture(ctx) {
        let mut mesh = Mesh::with_texture(backdrop.tex_id);
        let col = Color32::from_rgb(176, 180, 190);
        for &pos in &[
            rect.left_top(),
            rect.right_top(),
            rect.left_bottom(),
            rect.right_bottom(),
        ] {
            mesh.vertices.push(Vertex {
                pos,
                uv: screen_pos_to_uv(pos, &backdrop),
                color: col,
            });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        painter.add(mesh);
        painter.rect_filled(
            rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(14, 16, 22, 84),
        );
    } else {
        painter.rect_filled(
            rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(
                tokens.bg_sidebar.r(),
                tokens.bg_sidebar.g(),
                tokens.bg_sidebar.b(),
                (style.sidebar_alpha * 255.0).round() as u8,
            ),
        );
    }

    // Fine 1px glass separator edge on OpenGL / glow fallback only
    painter.line_segment(
        [
            Pos2::new(rect.right() - 0.5, rect.top()),
            Pos2::new(rect.right() - 0.5, rect.bottom()),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 34)),
    );
}

/// Renders the bottom HUD dock as refracting Liquid Glass (soft specular rim on wgpu, hairline on glow).
pub fn paint_hud_glass_dock(
    ctx: &Context,
    painter: &Painter,
    rect: Rect,
    style: &ThemeStyleParams,
    tokens: &Tokens,
) {
    if !is_rect_valid_and_finite(rect)
        || !ctx.screen_rect().is_positive()
        || !style.refraction_border
    {
        return;
    }
    if is_wgpu_glass_available(ctx) {
        let alpha = if active_glass_stage(ctx).is_some_and(|s| s.has_backdrop) {
            (style.hud_alpha * 0.72).clamp(0.24, 0.58)
        } else {
            (style.hud_alpha * 0.84).clamp(0.26, 0.76)
        };
        let tint = with_alpha(Color32::from_rgb(8, 10, 12), alpha);
        paint_glass_panel_ex(
            ctx,
            painter,
            rect,
            CornerRadius::ZERO,
            style,
            tint,
            26.0,
            20.0,
            0.8,
            0.0,
            false,
        );
        return;
    } else if let Some(backdrop) = active_backdrop_texture(ctx) {
        let mut mesh = Mesh::with_texture(backdrop.tex_id);
        let col = Color32::from_rgb(168, 172, 182);
        for &pos in &[
            rect.left_top(),
            rect.right_top(),
            rect.left_bottom(),
            rect.right_bottom(),
        ] {
            mesh.vertices.push(Vertex {
                pos,
                uv: screen_pos_to_uv(pos, &backdrop),
                color: col,
            });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        painter.add(mesh);
        painter.rect_filled(
            rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(14, 16, 22, 92),
        );
    } else {
        painter.rect_filled(
            rect,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(
                tokens.bg_sidebar.r(),
                tokens.bg_sidebar.g(),
                tokens.bg_sidebar.b(),
                (style.hud_alpha * 255.0).round() as u8,
            ),
        );
    }
    painter.line_segment(
        [
            Pos2::new(rect.left(), rect.top() + 0.5),
            Pos2::new(rect.right(), rect.top() + 0.5),
        ],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
    );
}

/// Renders an `egui::Frame` with smooth spring hover lift, subtle press feedback, and
/// blurred glass interior + bezel refraction beneath child widgets when in Liquid Glass mode.
pub fn show_themed_card<R>(
    ui: &mut Ui,
    frame: egui::Frame,
    radius: CornerRadius,
    hover_id: Id,
    style: &ThemeStyleParams,
    tokens: &Tokens,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    if !style.refraction_border {
        let orig_fill = frame.fill;
        let orig_stroke = frame.stroke;
        let orig_radius = frame.corner_radius;
        let mut frame = frame;
        frame.fill = Color32::TRANSPARENT;
        frame.stroke = Stroke::NONE;

        let mut prepared = frame.begin(ui);
        let bg_slot = prepared.content_ui.painter().add(Shape::Noop);
        let inner = add_contents(&mut prepared.content_ui);
        let frame_resp = prepared.end(ui);

        let pointer_pos = ui.input(|i| i.pointer.hover_pos());
        let hovered = pointer_pos.is_some_and(|pos| frame_resp.rect.contains(pos));
        let pressed = hovered && ui.input(|i| i.pointer.primary_down());
        let anim = crate::animation::animate_interaction(ui.ctx(), hover_id, hovered, pressed);
        let visual_rect = anim.transform_card_rect(frame_resp.rect);

        let fill = if orig_fill == Color32::TRANSPARENT {
            Color32::TRANSPARENT
        } else {
            lerp_rgba(
                orig_fill,
                style.surface_hover_fill(tokens),
                anim.hover_t * 0.55,
            )
        };
        let stroke_col = if orig_stroke.width <= 0.0 || orig_stroke.color == Color32::TRANSPARENT {
            Color32::TRANSPARENT
        } else {
            lerp_rgba(
                orig_stroke.color,
                blend_color(tokens.border_strong, tokens.accent, 0.35),
                anim.hover_t,
            )
        };
        let shape = egui::epaint::RectShape::new(
            visual_rect,
            orig_radius,
            fill,
            Stroke::new(orig_stroke.width, stroke_col),
            StrokeKind::Inside,
        );
        ui.painter().set(bg_slot, Shape::Rect(shape));
        return InnerResponse::new(inner, frame_resp);
    }

    let effective_radius = style.card_corner_radius(radius.nw as f32);
    let mut frame = frame;
    frame.stroke = Stroke::NONE;
    frame.corner_radius = effective_radius;
    frame.fill = Color32::TRANSPARENT;

    let mut prepared = frame.begin(ui);
    let overlay_slot = prepared.content_ui.painter().add(Shape::Noop);
    push_glass_panel_scope(ui.ctx());
    let inner = add_contents(&mut prepared.content_ui);
    pop_glass_panel_scope(ui.ctx());
    let frame_resp = prepared.end(ui);
    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let hovered = pointer_pos.is_some_and(|pos| frame_resp.rect.contains(pos));
    let pressed = hovered && ui.input(|i| i.pointer.primary_down());
    let anim = crate::animation::animate_interaction(ui.ctx(), hover_id, hovered, pressed);
    let visual_rect = anim.transform_card_rect(frame_resp.rect);

    let mut under_shapes = Vec::new();
    collect_glass_underlay_shapes(
        ui.ctx(),
        visual_rect,
        effective_radius,
        style,
        tokens,
        anim.hover_t,
        false,
        &mut under_shapes,
    );
    if !under_shapes.is_empty() {
        ui.painter().set(overlay_slot, Shape::Vec(under_shapes));
    }

    if !is_wgpu_glass_available(ui.ctx()) {
        paint_refractive_gradient_border(
            ui.painter(),
            visual_rect,
            effective_radius.nw as f32,
            style.refraction_top_left,
            style.refraction_bottom_right,
            tokens.accent,
            smoothed_pointer_pos(ui.ctx()),
            style.specular_radius_card,
            anim.hover_t,
        );
    }

    InnerResponse::new(inner, frame_resp)
}

fn smoothed_pointer_pos(ctx: &Context) -> Option<Pos2> {
    let raw = ctx.input(|i| i.pointer.hover_pos())?;
    let sm = crate::animation::animate_spring_vec2(
        ctx,
        Id::new("mq_glass_cursor_pos"),
        raw.to_vec2(),
        crate::animation::SpringConfig::snappy()
            .with_stiffness(650.0)
            .with_damping(42.0)
            .with_epsilon(0.35),
    );
    Some(sm.to_pos2())
}

fn build_vertical_rounded_fade_mesh(
    rect: Rect,
    top_radius: f32,
    top_col: Color32,
    bot_col: Color32,
) -> Option<Mesh> {
    if !rect.is_positive() {
        return None;
    }
    let inset = (top_radius * 0.35).min(rect.width() * 0.25);
    let mut mesh = Mesh::default();
    mesh.vertices.push(Vertex {
        pos: Pos2::new(rect.left() + inset, rect.top()),
        uv: Pos2::ZERO,
        color: top_col,
    });
    mesh.vertices.push(Vertex {
        pos: Pos2::new(rect.right() - inset, rect.top()),
        uv: Pos2::ZERO,
        color: top_col,
    });
    mesh.vertices.push(Vertex {
        pos: Pos2::new(rect.left() + inset * 0.25, rect.bottom()),
        uv: Pos2::ZERO,
        color: bot_col,
    });
    mesh.vertices.push(Vertex {
        pos: Pos2::new(rect.right() - inset * 0.25, rect.bottom()),
        uv: Pos2::ZERO,
        color: bot_col,
    });
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    Some(mesh)
}

/// Delicate 1.0px Serpantinum specular rim (`hair = exp(-t/1.1)` + 5px meniscus `wide`),
/// lit by `lightDir = normalize(-0.55, -0.83)` with gentle hover direction steering.
#[allow(clippy::too_many_arguments)]
fn collect_refractive_gradient_border_shapes(
    rect: Rect,
    radius: f32,
    top_left_col: Color32,
    bottom_right_col: Color32,
    _accent_col: Color32,
    cursor: Option<Pos2>,
    spec_radius: f32,
    hover_t: f32,
    out: &mut Vec<Shape>,
) {
    let r = radius.clamp(0.0, (rect.width().min(rect.height()) * 0.49).max(0.0));
    if r < 1.0 {
        out.push(Shape::rect_stroke(
            rect,
            CornerRadius::ZERO,
            Stroke::new(1.0_f32, top_left_col),
            StrokeKind::Inside,
        ));
        return;
    }

    let ring = build_rounded_perimeter_ring(rect, r, 7);
    let n = ring.len();
    if n < 8 {
        return;
    }

    let base_light = egui::vec2(-0.5523, -0.8336);
    let mid_neutral = Color32::from_rgba_unmultiplied(215, 222, 232, 24);

    let hair_w = 1.0_f32 + 0.15 * hover_t;
    let wide_w = 3.0_f32;
    let mut hair_mesh = Mesh::default();
    let mut wide_mesh = Mesh::default();

    for &(outer_pt, normal) in &ring {
        let mut light_dir = base_light;
        if let Some(cur) = cursor {
            let to_cur = cur - outer_pt;
            let cd = to_cur.length();
            if cd > 1.0 && cd < spec_radius {
                let cdir = to_cur / cd;
                let mix_t = 0.4 * hover_t * (1.0 - cd / spec_radius.max(1.0));
                let blended = light_dir * (1.0 - mix_t) + cdir * mix_t;
                let blen = blended.length();
                if blen > 1e-4 {
                    light_dir = blended / blen;
                }
            }
        }

        // Exact Serpantinum facing & spec formula (liquid_glass.frag lines 310-311)
        let facing = (normal.x * light_dir.x + normal.y * light_dir.y).clamp(-1.0, 1.0);
        let col = if facing >= 0.0 {
            let k = facing.powf(1.6);
            lerp_rgba(mid_neutral, top_left_col, k)
        } else {
            let k = (-facing).powf(2.2) * 0.55;
            lerp_rgba(mid_neutral, bottom_right_col, k)
        };

        let inner_hair = outer_pt - normal * hair_w;
        hair_mesh.vertices.push(Vertex {
            pos: outer_pt,
            uv: Pos2::ZERO,
            color: col,
        });
        hair_mesh.vertices.push(Vertex {
            pos: inner_hair,
            uv: Pos2::ZERO,
            color: col,
        });

        let wide_a = (col.a() as f32 * 0.09).round().clamp(0.0, 15.0) as u8;
        wide_mesh.vertices.push(Vertex {
            pos: inner_hair,
            uv: Pos2::ZERO,
            color: Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), wide_a),
        });
        wide_mesh.vertices.push(Vertex {
            pos: outer_pt - normal * wide_w,
            uv: Pos2::ZERO,
            color: Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 0),
        });
    }

    for i in 0..n {
        let next = (i + 1) % n;
        let o0 = (i * 2) as u32;
        let i0 = o0 + 1;
        let o1 = (next * 2) as u32;
        let i1 = o1 + 1;
        hair_mesh.add_triangle(o0, o1, i0);
        hair_mesh.add_triangle(o1, i1, i0);
        wide_mesh.add_triangle(o0, o1, i0);
        wide_mesh.add_triangle(o1, i1, i0);
    }

    if r >= 5.0 {
        out.push(Shape::Mesh(wide_mesh.into()));
    }
    out.push(Shape::Mesh(hair_mesh.into()));
}

#[allow(clippy::too_many_arguments)]
fn paint_refractive_gradient_border(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    top_left_col: Color32,
    bottom_right_col: Color32,
    accent_col: Color32,
    cursor: Option<Pos2>,
    spec_radius: f32,
    hover_t: f32,
) {
    let mut shapes = Vec::new();
    collect_refractive_gradient_border_shapes(
        rect,
        radius,
        top_left_col,
        bottom_right_col,
        accent_col,
        cursor,
        spec_radius,
        hover_t,
        &mut shapes,
    );
    for shape in shapes {
        painter.add(shape);
    }
}

#[inline]
pub fn lerp_rgba(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgba_unmultiplied(
        ((a.r() as f32) * inv + (b.r() as f32) * t).round() as u8,
        ((a.g() as f32) * inv + (b.g() as f32) * t).round() as u8,
        ((a.b() as f32) * inv + (b.b() as f32) * t).round() as u8,
        ((a.a() as f32) * inv + (b.a() as f32) * t).round() as u8,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_params_resolve_for_liquid_glass_translucent_and_solid() {
        let solid = ThemeStyleParams::from_config(&ThemeConfig::preset_matte_dark());
        assert!(!solid.compositor_transparent);
        assert!(!solid.refraction_border);
        assert!(!solid.animated_ambient_bg);
        assert!(!solid.cursor_specular_glow);
        assert_eq!(solid.window_alpha, 1.0);

        let glass = ThemeStyleParams::from_config(&ThemeConfig::preset_liquid_glass());
        assert!(glass.compositor_transparent);
        assert!(glass.refraction_border);
        assert!(glass.animated_ambient_bg);
        assert!(glass.cursor_specular_glow);
        assert!(glass.backdrop_blur_strength > 0.5);
        assert!(glass.window_alpha < 1.0);
        assert!(glass.surface_alpha < 1.0);
        assert_eq!(glass.card_corner_radius(24.0), CornerRadius::same(24));
        assert_eq!(glass.card_corner_radius(8.0), CornerRadius::same(24));
        assert_eq!(glass.card_corner_radius(16.0), CornerRadius::same(16));
        assert_eq!(
            glass.control_corner_radius(32.0, CornerRadius::same(6)),
            CornerRadius::same(16)
        );
        assert_eq!(
            glass.modal_corner_radius(CornerRadius::same(8)),
            CornerRadius::same(24)
        );

        let trans = ThemeStyleParams::from_config(&ThemeConfig::preset_translucent());
        assert!(trans.compositor_transparent);
        assert!(!trans.refraction_border);
        assert!(!trans.animated_ambient_bg);
        assert!(!trans.cursor_specular_glow);
        assert!(trans.window_alpha < 1.0);
        assert!(trans.surface_alpha < 1.0);
    }

    #[test]
    fn liquid_glass_and_translucent_render_without_panics() {
        let ctx = Context::default();
        for cfg in [
            ThemeConfig::preset_liquid_glass(),
            ThemeConfig::preset_translucent(),
        ] {
            let tokens = Tokens::from_config(&cfg);
            let style = ThemeStyleParams::from_config(&cfg);
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1180.0, 740.0))),
                events: vec![egui::Event::PointerMoved(Pos2::new(240.0, 180.0))],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect = ui.max_rect();
                    if cfg.preset == ThemePreset::LiquidGlass {
                        paint_liquid_glass_ambient_backdrop(
                            ctx,
                            ui.painter(),
                            rect,
                            &style,
                            &tokens,
                            true,
                        );
                    } else {
                        paint_translucent_clean_backdrop(ui.painter(), rect, &style, &tokens);
                    }
                    let frame = crate::theme::solid_card_frame_with_config(&tokens, &cfg);
                    show_themed_card(
                        ui,
                        frame,
                        CornerRadius::same(10),
                        Id::new("test_card"),
                        &style,
                        &tokens,
                        |ui| {
                            ui.label("Glass label");
                        },
                    );
                });
            });
        }
    }

    #[test]
    fn glass_wallpaper_samples_stay_within_frosted_chroma_budget() {
        let cfg = ThemeConfig::preset_liquid_glass();
        let style = ThemeStyleParams::from_config(&cfg);
        let tokens = Tokens::from_config(&cfg);
        for iy in 0..=8 {
            for ix in 0..=12 {
                let c = sample_liquid_glass_wallpaper(
                    ix as f32 / 12.0,
                    iy as f32 / 8.0,
                    0.5,
                    &style,
                    &tokens,
                );
                let r = c.r() as f32 / 255.0;
                let g = c.g() as f32 / 255.0;
                let b = c.b() as f32 / 255.0;
                let cmax = r.max(g).max(b);
                let cmin = r.min(g).min(b);
                let delta = cmax - cmin;
                let sat = if cmax > 0.0 { delta / cmax } else { 0.0 };
                assert!(
                    !(sat > 0.45 && delta > 0.22 && cmax > 0.25),
                    "wallpaper sample {:?} exceeds frosted budget (sat={sat:.3}, delta={delta:.3})",
                    c
                );
            }
        }
    }

    #[test]
    fn gpu_liquid_glass_uniforms_alignment_dpi_scaling_and_callback_dispatch() {
        assert_eq!(std::mem::size_of::<GlassElementUniforms>(), 96);
        assert_eq!(std::mem::size_of::<GlassElementUniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<ScenePanel>(), 48);
        assert_eq!(std::mem::size_of::<SceneFill>(), 32);
        assert_eq!(std::mem::size_of::<crate::theme::SceneData>(), 2368);
        assert_eq!(std::mem::size_of::<crate::theme::SceneData>() % 16, 0);

        let ctx = Context::default();
        ctx.set_pixels_per_point(2.0);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        let cfg = ThemeConfig::preset_liquid_glass();
        let style = ThemeStyleParams::from_config(&cfg);
        let tokens = Tokens::from_config(&cfg);
        let rect = Rect::from_min_size(Pos2::new(10.0, 20.0), egui::vec2(200.0, 80.0));

        // 1. Without wgpu initialized, falls back cleanly to non-Callback translucent shapes
        let mut fallback_shapes = Vec::new();
        collect_glass_underlay_shapes(
            &ctx,
            rect,
            CornerRadius::same(24),
            &style,
            &tokens,
            0.5,
            false,
            &mut fallback_shapes,
        );
        assert!(fallback_shapes
            .iter()
            .all(|s| !matches!(s, Shape::Callback(_))));
        let has_translucent_rect = fallback_shapes.iter().any(|s| {
            matches!(
                s,
                Shape::Rect(rs) if rs.fill.a() > 40 && rs.fill.a() < 220
            )
        });
        assert!(
            has_translucent_rect,
            "OpenGL/glow fallback must render translucent frosted glass fill (not opaque)"
        );

        // 2. Without active stage backdrop, GPU element uniforms select TransparentPanel (elem_kind == 3.0)
        crate::theme::mark_wgpu_glass_available_for_test(&ctx);
        let transparent_p = compute_element_uniforms(
            &ctx,
            rect,
            24.0,
            32.0,
            24.0,
            0.0,
            [0.03, 0.04, 0.05, 0.24],
            ELEM_KIND_PANEL,
            true,
            0.5,
            [0.0, 0.0],
            [0.0, 0.0],
            0.0,
            0.0,
            1.0,
            &style,
        )
        .expect("transparent panel uniforms");
        assert!(transparent_p.stage.is_none());
        assert_eq!(transparent_p.uniforms.meta[0], ELEM_KIND_TRANSPARENT_PANEL);
        assert_eq!(
            transparent_p.uniforms.rect_center_half,
            [220.0, 120.0, 200.0, 80.0]
        );
        assert_eq!(transparent_p.uniforms.params[3], 48.0);

        // 3. With active procedural Silk stage, panel stays ELEM_KIND_PANEL and lens becomes ELEM_KIND_LENS
        crate::theme::store_active_glass_stage(
            &ctx,
            Some(ActiveGlassStage {
                has_backdrop: true,
                kind: 0,
                time_sec: 0.0,
                custom_img: None,
                dim_rgb: [0.04, 0.04, 0.04],
                dim_alpha: 0.14,
                window_alpha: 0.96,
                is_bright: false,
                glass_cfg: cfg.liquid_glass,
                generation: 1,
            }),
        );

        let panel_p = compute_element_uniforms(
            &ctx,
            rect,
            24.0,
            38.0,
            32.0,
            0.0,
            [0.03, 0.04, 0.05, 0.24],
            ELEM_KIND_PANEL,
            true,
            0.5,
            [0.0, 0.0],
            [0.0, 0.0],
            0.0,
            0.0,
            1.0,
            &style,
        )
        .expect("panel uniforms");
        assert!(panel_p.stage.is_some());
        assert_eq!(panel_p.uniforms.meta[0], ELEM_KIND_PANEL);
        assert_eq!(panel_p.uniforms.meta[1], 1.0);

        // Split compare stack toggles FLAG_SPLIT_COMPARE cleanly and restores when popped
        push_split_compare_x(&ctx, 100.0);
        assert_eq!(active_split_compare_x(&ctx), Some(100.0));
        let split_p = compute_element_uniforms(
            &ctx,
            rect,
            24.0,
            38.0,
            32.0,
            0.0,
            [0.03, 0.04, 0.05, 0.24],
            ELEM_KIND_PANEL,
            true,
            0.0,
            [0.0, 0.0],
            [0.0, 0.0],
            0.0,
            0.0,
            1.0,
            &style,
        )
        .expect("split uniforms");
        assert_eq!(split_p.split_x_px, Some(200.0));
        assert_ne!((split_p.uniforms.meta[2] as u32) & FLAG_SPLIT_COMPARE, 0);
        pop_split_compare_x(&ctx);
        assert_eq!(active_split_compare_x(&ctx), None);

        // Glass panel scope turns buttons into inward-refracting Lenses (elem_kind == 1.0)
        assert!(!is_inside_glass_panel(&ctx));
        push_glass_panel_scope(&ctx);
        assert!(is_inside_glass_panel(&ctx));
        let mut scoped_btn = Vec::new();
        collect_glass_underlay_shapes(
            &ctx,
            rect,
            CornerRadius::same(16),
            &style,
            &tokens,
            0.2,
            true,
            &mut scoped_btn,
        );
        assert_eq!(scoped_btn.len(), 1);
        assert!(matches!(scoped_btn[0], Shape::Callback(_)));
        let lens_cb = match &scoped_btn[0] {
            Shape::Callback(cb) => cb
                .callback
                .downcast_ref::<egui_wgpu::Callback>()
                .expect("expected egui_wgpu::Callback"),
            _ => unreachable!(),
        };
        let _ = lens_cb;
        pop_glass_panel_scope(&ctx);
        assert!(!is_inside_glass_panel(&ctx));

        // Thick slab uniforms emit elem_kind == 2.0
        let thick_p = compute_element_uniforms(
            &ctx,
            rect,
            18.0,
            20.0,
            11.2,
            1.35,
            [1.0, 1.0, 1.0, 0.06],
            ELEM_KIND_THICK,
            true,
            0.0,
            [0.1, -0.2],
            [5.0, -3.0],
            0.4,
            1.0,
            1.0,
            &style,
        )
        .expect("thick uniforms");
        assert_eq!(thick_p.uniforms.meta[0], ELEM_KIND_THICK);
        assert!(thick_p.callback_rect.width() > rect.width() + 90.0);

        crate::theme::store_active_glass_stage(&ctx, None);
    }

    #[test]
    fn scissor_clamping_handles_zero_viewport_fractional_hidpi_and_edge_cases() {
        // Minimized 0x0 viewport -> None (never panics or emits 0-sized scissor)
        assert_eq!(
            clamp_scissor_rect_px(
                Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0)),
                1.5,
                [0, 0]
            ),
            None
        );
        assert_eq!(
            clamp_scissor_rect_px(
                Rect::from_min_size(Pos2::ZERO, egui::vec2(100.0, 100.0)),
                1.25,
                [1920, 0]
            ),
            None
        );

        // Rect::EVERYTHING (-inf..+inf) must clamp cleanly to full framebuffer
        assert_eq!(
            clamp_scissor_rect_px(Rect::EVERYTHING, 1.5, [1920, 1080]),
            Some([0, 0, 1920, 1080])
        );
        assert_eq!(
            clamp_scissor_rect_px(Rect::NOTHING, 1.5, [1920, 1080]),
            None
        );

        // Fractional Windows HiDPI (125%, 150%, 175%) with clip extending past screen bounds
        for (ppp, screen) in [
            (1.25_f32, [1920_u32, 1080_u32]),
            (1.5_f32, [2560, 1440]),
            (1.75_f32, [3840, 2160]),
        ] {
            let clip = Rect::from_min_max(Pos2::new(-12.3, 10.7), Pos2::new(5000.9, 5000.4));
            let [x, y, w, h] = clamp_scissor_rect_px(clip, ppp, screen).expect("valid scissor");
            assert!(
                x + w <= screen[0],
                "scissor x+w exceeds screen width at {ppp}x"
            );
            assert!(
                y + h <= screen[1],
                "scissor y+h exceeds screen height at {ppp}x"
            );
            assert!(w > 0 && h > 0);
        }

        // Completely off-screen or NaN clip -> None
        let offscreen = Rect::from_min_size(Pos2::new(2000.0, 0.0), egui::vec2(100.0, 100.0));
        assert_eq!(clamp_scissor_rect_px(offscreen, 1.25, [1920, 1080]), None);
        let nan_rect = Rect::from_min_max(Pos2::new(f32::NAN, 0.0), Pos2::new(50.0, 50.0));
        assert_eq!(clamp_scissor_rect_px(nan_rect, 1.5, [1920, 1080]), None);
    }

    #[test]
    fn gpu_liquid_glass_never_panics_on_tiny_or_zero_rects_at_fractional_hidpi() {
        let ctx = Context::default();
        crate::theme::mark_wgpu_glass_available_for_test(&ctx);
        let cfg = ThemeConfig::preset_liquid_glass();
        let style = ThemeStyleParams::from_config(&cfg);
        let tokens = Tokens::from_config(&cfg);

        for ppp in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            ctx.set_pixels_per_point(ppp);
            // Tiny 1x1 and 2x2 rects previously panicked in bevel_width.clamp(min, max)
            for tiny in [
                Rect::from_min_size(Pos2::new(5.0, 5.0), egui::vec2(1.0, 1.0)),
                Rect::from_min_size(Pos2::new(5.0, 5.0), egui::vec2(2.0, 3.0)),
                Rect::from_min_size(Pos2::new(5.0, 5.0), egui::vec2(0.0, 0.0)),
            ] {
                let mut shapes = Vec::new();
                collect_glass_underlay_shapes(
                    &ctx,
                    tiny,
                    CornerRadius::same(10),
                    &style,
                    &tokens,
                    0.5,
                    true,
                    &mut shapes,
                );
                if !tiny.is_positive() {
                    assert!(shapes.is_empty());
                }
            }
        }

        // Minimized 0x0 viewport emits no glass shapes (use fresh Context without pending zoom factor,
        // because egui overrides `RawInput::screen_rect` on the first pass after `set_pixels_per_point`).
        let zero_ctx = Context::default();
        crate::theme::mark_wgpu_glass_available_for_test(&zero_ctx);
        let zero_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(0.0, 0.0))),
            ..Default::default()
        };
        let _ = zero_ctx.run(zero_input, |ctx| {
            assert!(!ctx.screen_rect().is_positive());
            let mut shapes = Vec::new();
            collect_glass_underlay_shapes(
                ctx,
                Rect::from_min_size(Pos2::ZERO, egui::vec2(120.0, 48.0)),
                CornerRadius::same(8),
                &style,
                &tokens,
                0.0,
                false,
                &mut shapes,
            );
            assert!(shapes.is_empty());
        });
    }
}
