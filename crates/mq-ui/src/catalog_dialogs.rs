#![deny(clippy::await_holding_lock)]
//! Catalog overlays: project page, install / modpack confirmation dialog, manual download
//! dialog and the "Загрузки" queue. Rendering only: every action goes through `UiState` methods.

use egui::{Context, RichText, ScrollArea, Stroke, Ui, Vec2};
use mq_mods::ProjectKind;

use crate::catalog_flow::{format_size, InstallTarget, JobStatus, MdBlock};
use crate::catalog_view::{format_downloads, source_color, source_name};
use crate::state::{UiState, UiWorkerCommand};
use crate::theme::{Tokens, ACCENT_COBALT, RADIUS_CARD};
use crate::widgets::{
    danger_button, primary_emerald_button, secondary_glass_button, version_badge, VectorIcon,
};

fn window<'a>(ctx: &Context, title: &'a str) -> egui::Window<'a> {
    let tokens = Tokens::active(ctx);
    egui::Window::new(title)
        .collapsible(false)
        .resizable(true)
        .fade_in(false)
        .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
        .default_width(580.0)
        .max_width(780.0)
        .frame(
            egui::Frame::window(&egui::Style::default())
                .fill(tokens.bg_surface)
                .stroke(Stroke::new(1.2_f32, tokens.border_strong))
                .corner_radius(RADIUS_CARD)
                .inner_margin(egui::Margin::same(16)),
        )
}

/// Renders all catalog overlays. Call once per frame after the main panel.
pub fn show_overlays(ctx: &Context, state: &mut UiState) {
    project_window(ctx, state);
    install_window(ctx, state);
    manual_window(ctx, state);
    if state.jobs.active_count() > 0 {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
}

fn project_window(ctx: &Context, state: &mut UiState) {
    let Some((hit, anim)) = crate::animation::animate_modal_cached(
        ctx,
        egui::Id::new("mq_cat_project_modal"),
        state.project.open.clone(),
    ) else {
        return;
    };
    let tokens = Tokens::active(ctx);
    let mut close = false;
    let mut install_hit = false;
    let mut retry_project = false;
    let mut modpack_version: Option<usize> = None;
    let mut open = true;

    crate::animation::show_animated_modal_window(
        ctx,
        egui::Id::new("mq_cat_project_modal_win"),
        &anim,
        window(ctx, &hit.title).open(&mut open),
        |ui| {
            ui.horizontal_wrapped(|ui| {
                version_badge(ui, source_name(hit.source), source_color(hit.source));
                ui.label(
                    RichText::new(format!(
                        "{}  |  {} загрузок",
                        hit.author,
                        format_downloads(hit.downloads)
                    ))
                    .color(tokens.text_muted)
                    .small(),
                );
            });
            ui.add_space(8.0);

            if state.project.loading {
                for _ in 0..3 {
                    crate::catalog_view::skeleton_card(ui);
                    ui.add_space(4.0);
                }
                return;
            }
            if let Some(err) = &state.project.error {
                ui.label(RichText::new(err).color(tokens.danger));
                if secondary_glass_button(ui, None, "Повторить").clicked() {
                    retry_project = true;
                }
                return;
            }

            let is_pack = hit.project_kind == ProjectKind::Modpack;
            if !is_pack
                && primary_emerald_button(ui, Some(VectorIcon::Plus), "Установить").clicked()
            {
                install_hit = true;
            }
            ui.add_space(8.0);

            ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
                for block in &state.project.blocks {
                    render_block(ui, block, &tokens);
                }
                ui.add_space(12.0);
                ui.label(RichText::new("Версии").color(tokens.text).strong());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Версия MC:").color(tokens.text_muted).small());
                    ui.add(
                        egui::TextEdit::singleline(&mut state.project.filter_mc)
                            .desired_width(80.0),
                    );
                });
                let indices = state.project.filtered_versions();
                if indices.is_empty() {
                    ui.label(RichText::new("Нет подходящих версий").color(tokens.text_muted));
                }
                if let Some(page) = &state.project.page {
                    for i in indices.into_iter().take(50) {
                        let v = &page.versions[i];
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&v.version_number).color(tokens.text));
                            ui.label(
                                RichText::new(v.game_versions.join(", "))
                                    .color(tokens.text_muted)
                                    .small(),
                            );
                            if is_pack
                                && secondary_glass_button(
                                    ui,
                                    Some(VectorIcon::Plus),
                                    "Создать сборку",
                                )
                                .clicked()
                            {
                                modpack_version = Some(i);
                            }
                        });
                    }
                }
            });
        },
    );

    if anim.is_closing {
        return;
    }

    if !open {
        close = true;
    }
    if retry_project && !close {
        state.open_project(hit.clone());
    }
    if let Some(i) = modpack_version {
        if let Some(v) = state
            .project
            .page
            .as_ref()
            .and_then(|p| p.versions.get(i).cloned())
        {
            state.open_install_modpack(hit.clone(), v);
        }
    }
    if install_hit {
        state.open_install_content(hit);
        close = true;
    }
    if close {
        state.project.close();
    }
}

fn render_external_link(ui: &mut Ui, label: &str, url: &str, tokens: &Tokens) {
    let resp = ui
        .add(egui::Link::new(RichText::new(label).color(tokens.accent)))
        .on_hover_text(url);
    if resp.clicked() && crate::catalog_flow::is_safe_http_url(url) {
        let _ = crate::opener::open_that(url);
    }
}

fn render_block(ui: &mut Ui, block: &MdBlock, tokens: &Tokens) {
    match block {
        MdBlock::Heading { text, .. } => {
            ui.add_space(4.0);
            ui.label(RichText::new(text).color(tokens.text).strong());
        }
        MdBlock::Paragraph { text, links } => {
            ui.label(RichText::new(text).color(tokens.text));
            for (label, url) in links {
                render_external_link(ui, label, url, tokens);
            }
        }
        MdBlock::ListItem { text } => {
            ui.label(RichText::new(format!("- {text}")).color(tokens.text));
        }
        MdBlock::Quote { text } => {
            ui.label(RichText::new(text).color(tokens.text_muted).italics());
        }
        MdBlock::Code { text } => {
            ui.label(RichText::new(text).monospace().color(tokens.text_muted));
        }
        MdBlock::Rule => {
            ui.separator();
        }
        MdBlock::Image { alt, url } => {
            render_external_link(
                ui,
                if alt.is_empty() {
                    "Изображение"
                } else {
                    alt
                },
                url,
                tokens,
            );
        }
    }
}

#[derive(Clone)]
struct InstallClosingPreview {
    title: String,
    heading: String,
}

fn install_window(ctx: &Context, state: &mut UiState) {
    let modal_id = egui::Id::new("mq_cat_install_modal");
    let anim = crate::animation::animate_modal_presence(ctx, modal_id, state.install.is_some());
    if !anim.should_render {
        ctx.data_mut(|d| {
            d.insert_temp::<Option<InstallClosingPreview>>(modal_id.with("preview"), None);
        });
        return;
    }

    let tokens = Tokens::active(ctx);
    let mut cancel = false;
    let mut confirm = false;
    let mut retry = false;
    let mut new_target = None;
    let mut toggled: Option<String> = None;
    let instances: Vec<_> = state
        .instances
        .iter()
        .map(|i| (i.id.clone(), i.name.clone()))
        .collect();

    let title_owned: String = if let Some(d) = state.install.as_ref() {
        let t = if d.is_modpack() {
            "Создать инстанс из сборки"
        } else if d.is_batch() {
            "Пакетная установка"
        } else {
            "Установка"
        }
        .to_string();
        let heading = if d.is_batch() {
            format!("Выбрано проектов: {}", 1 + d.batch_hits.len())
        } else {
            d.hit.title.clone()
        };
        ctx.data_mut(|data| {
            data.insert_temp(
                modal_id.with("preview"),
                Some(InstallClosingPreview {
                    title: t.clone(),
                    heading,
                }),
            );
        });
        t
    } else {
        ctx.data(|data| {
            data.get_temp::<Option<InstallClosingPreview>>(modal_id.with("preview"))
                .flatten()
        })
        .map_or_else(|| "Установка".to_string(), |p| p.title)
    };

    crate::animation::show_animated_modal_window(
        ctx,
        egui::Id::new("mq_cat_install_modal_win"),
        &anim,
        window(ctx, &title_owned),
        |ui| {
            let Some(d) = state.install.as_mut() else {
                let heading = ctx
                    .data(|data| {
                        data.get_temp::<Option<InstallClosingPreview>>(modal_id.with("preview"))
                            .flatten()
                    })
                    .map(|p| p.heading)
                    .unwrap_or_default();
                if !heading.is_empty() {
                    ui.label(RichText::new(heading).color(tokens.text).strong());
                    ui.add_space(12.0);
                }
                ui.horizontal(|ui| {
                    let _ = primary_emerald_button(ui, Some(VectorIcon::Plus), "Установить");
                    let _ = secondary_glass_button(ui, None, "Отмена");
                });
                return;
            };
            if d.is_batch() {
                let count = 1 + d.batch_hits.len();
                ui.label(
                    RichText::new(format!("Выбрано проектов: {count}"))
                        .color(tokens.text)
                        .strong(),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                    for h in d.all_hits() {
                        version_badge(ui, &h.title, source_color(h.source));
                    }
                });
            } else {
                ui.label(RichText::new(&d.hit.title).color(tokens.text).strong());
            }
            ui.add_space(8.0);

            if d.is_modpack() {
                if let InstallTarget::NewInstance { name } = &mut d.target {
                    ui.label(
                        RichText::new("Название инстанса")
                            .color(tokens.text_muted)
                            .small(),
                    );
                    ui.text_edit_singleline(name);
                }
            } else if let InstallTarget::Existing(current) = d.target.clone() {
                ui.label(RichText::new("Инстанс").color(tokens.text_muted).small());
                egui::ComboBox::from_id_salt("install_target")
                    .selected_text(
                        instances
                            .iter()
                            .find(|(id, _)| *id == current)
                            .map_or_else(|| current.to_string(), |(_, n)| n.clone()),
                    )
                    .show_ui(ui, |ui| {
                        for (id, name) in &instances {
                            if ui.selectable_label(*id == current, name).clicked() && *id != current
                            {
                                new_target = Some(id.clone());
                            }
                        }
                    });
            }
            ui.add_space(8.0);

            if d.loading {
                crate::catalog_view::skeleton_card(ui);
            }
            if let Some(err) = &d.error {
                ui.label(RichText::new(err).color(tokens.danger));
                if secondary_glass_button(ui, None, "Повторить проверку").clicked()
                {
                    retry = true;
                }
            }

            if let Some(p) = &d.preview {
                ui.label(
                    RichText::new(format!(
                        "Minecraft {}  |  {}{}",
                        p.mc_version,
                        p.loader.as_str(),
                        p.loader_version
                            .as_deref()
                            .map(|v| format!(" {v}"))
                            .unwrap_or_default()
                    ))
                    .color(tokens.text),
                );
                ui.label(
                    RichText::new(format!(
                        "Файлов: {}  |  Размер: {}",
                        p.file_count,
                        format_size(p.total_size)
                    ))
                    .color(tokens.text_muted),
                );
                if !p.blocked.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "{} файл(ов) нужно будет скачать вручную",
                            p.blocked.len()
                        ))
                        .color(tokens.warning),
                    );
                }
                ui.label(
                    RichText::new("Команды запуска из архива игнорируются.")
                        .color(tokens.text_muted)
                        .small(),
                );
                ui.checkbox(
                    &mut d.confirm_modpack,
                    "Я хочу создать новый инстанс из этой сборки",
                );
            }

            if let Some(plan) = d.plan.clone() {
                let selected_count = plan.downloads.iter().filter(|dl| !dl.is_dependency).count();
                let dep_count = plan.downloads.iter().filter(|dl| dl.is_dependency).count();
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Будет установлено")
                            .color(tokens.text)
                            .strong(),
                    );
                    if dep_count > 0 || d.is_batch() {
                        ui.label(
                            RichText::new(format!(
                                "Выбрано: {selected_count} · Обязательные зависимости: {dep_count}"
                            ))
                            .color(tokens.text_muted)
                            .small(),
                        );
                    }
                });
                ui.add_space(4.0);
                ScrollArea::vertical()
                    .id_salt("install_plan_scroll")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        for dl in &plan.downloads {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&dl.filename).color(tokens.text));
                                ui.label(
                                    RichText::new(format_size(dl.size))
                                        .color(tokens.text_muted)
                                        .small(),
                                );
                                if dl.is_dependency {
                                    version_badge(ui, "зависимость", ACCENT_COBALT);
                                } else if d.is_batch() || dep_count > 0 {
                                    version_badge(ui, "выбран", tokens.accent);
                                }
                                if dl.is_download_blocked() {
                                    version_badge(ui, "вручную", tokens.warning);
                                }
                            });
                        }
                        if !plan.optional_dependencies.is_empty() {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Необязательные зависимости")
                                    .color(tokens.text_muted),
                            );
                            for o in &plan.optional_dependencies {
                                if let Some(pid) = &o.project_id {
                                    let mut on = d.selected_optionals.contains(pid);
                                    let label =
                                        d.titles.get(pid).cloned().unwrap_or_else(|| pid.clone());
                                    if ui.checkbox(&mut on, label).changed() {
                                        toggled = Some(pid.clone());
                                    }
                                }
                            }
                        }
                        for b in &plan.blocked_downloads {
                            ui.label(
                                RichText::new(format!("Вручную: {}", b.filename))
                                    .color(tokens.warning)
                                    .small(),
                            );
                        }
                    });
            }

            ui.add_space(12.0);
            let manual_only = d.plan.as_ref().is_some_and(|p| {
                !p.blocked_downloads.is_empty()
                    && p.downloads
                        .iter()
                        .all(mq_mods::ResolvedModDownload::is_download_blocked)
            });
            let btn_label = if manual_only {
                "Скачать вручную"
            } else if d.is_batch() {
                "Установить все"
            } else {
                "Установить"
            };
            ui.horizontal(|ui| {
                ui.add_enabled_ui(d.can_confirm(), |ui| {
                    if primary_emerald_button(ui, Some(VectorIcon::Plus), btn_label).clicked() {
                        confirm = true;
                    }
                });
                if secondary_glass_button(ui, None, "Отмена").clicked() {
                    cancel = true;
                }
            });
        },
    );

    if anim.is_closing {
        return;
    }

    if let Some(pid) = toggled {
        if let Some(d) = state.install.as_mut() {
            d.toggle_optional(&pid);
        }
        state.replan_install();
    }
    if let Some(id) = new_target {
        state.set_install_target(id);
    }
    if cancel {
        state.install = None;
    } else if retry && !state.install.as_ref().is_some_and(|d| d.loading) {
        state.replan_install();
    } else if confirm {
        state.confirm_install();
    }
}

fn manual_window(ctx: &Context, state: &mut UiState) {
    let anim = crate::animation::animate_modal_presence(
        ctx,
        egui::Id::new("mq_cat_manual_modal"),
        state.manual.open,
    );
    if !anim.should_render {
        return;
    }
    let tokens = Tokens::active(ctx);
    let mut close = false;
    let mut open_url: Option<String> = None;
    crate::animation::show_animated_modal_window(
        ctx,
        egui::Id::new("mq_cat_manual_modal_win"),
        &anim,
        window(ctx, "Эти файлы нужно скачать вручную"),
        |ui| {
            ui.label(
                RichText::new(
                    "Автор проекта запретил автоматическую загрузку. Скачайте файлы в браузере: \
                     они будут найдены в папке загрузок и добавлены автоматически.",
                )
                .color(tokens.text_muted),
            );
            ui.label(
                RichText::new(format!("Папка: {}", state.manual.watch_dir_label))
                    .color(tokens.text_muted)
                    .small(),
            );
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Осталось: {}", state.manual.remaining()))
                        .color(tokens.text)
                        .strong(),
                );
                ui.label(
                    RichText::new("Перетащите скачанный файл в окно лаунчера")
                        .color(tokens.text_muted)
                        .small(),
                );
            });
            ui.add_space(8.0);
            for b in &state.manual.pending {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&b.filename).color(tokens.text));
                    if secondary_glass_button(ui, None, "Открыть страницу").clicked()
                    {
                        open_url = Some(b.webpage_url.clone());
                    }
                });
            }
            for name in &state.manual.completed {
                ui.label(RichText::new(format!("Получено: {name}")).color(tokens.accent));
            }
            if let Some(m) = &state.manual.message {
                ui.label(RichText::new(m).color(tokens.accent));
            }
            ui.add_space(8.0);
            if secondary_glass_button(ui, None, "Закрыть").clicked() {
                close = true;
            }
        },
    );
    if anim.is_closing {
        return;
    }
    if let Some(url) = open_url {
        if crate::catalog_flow::is_safe_http_url(&url) {
            if let Err(err) = crate::opener::open_that(&url) {
                state.status_message = Some((format!("Не удалось открыть ссылку: {err}"), true));
            }
        }
    }
    if close {
        state.manual.open = false;
    }
    // Files dragged into the window are handed to the watcher immediately.
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .filter_map(|f| f.path.clone())
            .collect()
    });
    // Poll the downloads folder at most every 2 seconds.
    let due = state
        .manual
        .last_poll
        .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(2));
    if state.manual.open && (due || !dropped.is_empty()) {
        state.manual.last_poll = Some(std::time::Instant::now());
        let _ = state.cmd_sender.send(UiWorkerCommand::PollManual {
            generation: state.manual_generation,
            dropped,
        });
    }
    ctx.request_repaint_after(std::time::Duration::from_secs(2));
}

/// Renders one compact row for an install job and records any cancel/retry action.
fn render_job_row(
    ui: &mut Ui,
    j: &crate::catalog_flow::InstallJob,
    tokens: &Tokens,
    cancel: &mut Option<u64>,
    retry: &mut Option<u64>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 2.0);
        ui.label(RichText::new(&j.title).color(tokens.text).small().strong());
        ui.label(
            RichText::new(&j.target_label)
                .color(tokens.text_muted)
                .small(),
        );
        match &j.status {
            JobStatus::Running => {
                let smooth_prog = crate::animation::animate_spring_f32(
                    ui.ctx(),
                    egui::Id::new(("mq_cat_job_prog", j.id)),
                    j.progress(),
                    crate::animation::SpringConfig::smooth(),
                )
                .clamp(0.0, 1.0);
                ui.add(
                    egui::ProgressBar::new(smooth_prog)
                        .desired_width(140.0)
                        .text(format!("{}/{}", j.done_files, j.total_files)),
                );
                if danger_button(ui, None, "Отмена").clicked() {
                    *cancel = Some(j.id);
                }
            }
            JobStatus::Done => version_badge(ui, "Готово", tokens.accent),
            JobStatus::Cancelled => {
                version_badge(ui, "Отменено", tokens.warning);
                if secondary_glass_button(ui, None, "Повторить").clicked() {
                    *retry = Some(j.id);
                }
            }
            JobStatus::Failed(e) => {
                ui.add(egui::Label::new(RichText::new(e).color(tokens.danger).small()).truncate())
                    .on_hover_text(e);
                if secondary_glass_button(ui, None, "Повторить").clicked() {
                    *retry = Some(j.id);
                }
            }
        }
    });
}

/// "Загрузки" queue of catalog jobs, shown in a compact height-bounded bar.
pub fn jobs_panel(ui: &mut Ui, state: &mut UiState) {
    if state.jobs.jobs.is_empty() {
        return;
    }
    let tokens = Tokens::active(ui.ctx());
    let has_finished = state.jobs.jobs.iter().any(|j| !j.is_active());
    let mut clear_finished = false;
    let mut cancel = None;
    let mut retry = None;

    ui.add_space(4.0);
    egui::Frame::new()
        .fill(tokens.bg_surface)
        .stroke(Stroke::new(1.0_f32, tokens.border))
        .corner_radius(RADIUS_CARD)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if state.jobs.jobs.len() == 1 {
                let job = &state.jobs.jobs[0];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 2.0);
                    ui.label(RichText::new("Загрузки:").color(tokens.text_muted).small());
                    render_job_row(ui, job, &tokens, &mut cancel, &mut retry);
                    if has_finished {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if secondary_glass_button(ui, None, "Очистить завершённые").clicked()
                            {
                                clear_finished = true;
                            }
                        });
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Загрузки ({})", state.jobs.jobs.len()))
                            .color(tokens.text)
                            .small()
                            .strong(),
                    );
                    if has_finished
                        && secondary_glass_button(ui, None, "Очистить завершённые").clicked()
                    {
                        clear_finished = true;
                    }
                });
                ScrollArea::vertical()
                    .id_salt(ui.id().with("catalog_jobs_scroll"))
                    .max_height(56.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for j in &state.jobs.jobs {
                            render_job_row(ui, j, &tokens, &mut cancel, &mut retry);
                        }
                    });
            }
        });

    if clear_finished {
        state.jobs.remove_finished();
    }
    if let Some(id) = cancel {
        state.cancel_job(id);
    }
    if let Some(id) = retry {
        state.retry_job(id);
    }
}
