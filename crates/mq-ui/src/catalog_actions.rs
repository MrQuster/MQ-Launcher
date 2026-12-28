#![deny(clippy::await_holding_lock)]
//! UI-thread actions of the catalog flows: they only mutate state and enqueue worker commands.

use std::collections::BTreeSet;

use mq_core::{InstanceId, ModLoaderKind};
use mq_mods::{CatalogHit, ProjectKind, ProjectVersion};

use crate::catalog_flow::{InstallDialog, InstallTarget, RetrySpec};
use crate::catalog_ops::PlanRequest;
use crate::state::{UiState, UiWorkerCommand};

const WORKER_UNAVAILABLE: &str = "Служба фоновых задач недоступна. Повторите попытку.";
const VANILLA_MOD_UNSUPPORTED: &str =
    "Vanilla не загружает моды. Выберите инстанс с Fabric, Forge, NeoForge или Quilt. Датапаки устанавливаются через раздел миров.";

fn catalog_target_error(kind: ProjectKind, loader: ModLoaderKind) -> Option<&'static str> {
    (kind == ProjectKind::Mod && loader == ModLoaderKind::Vanilla)
        .then_some(VANILLA_MOD_UNSUPPORTED)
}

/// Loader filter for a content kind: only mods (and modpacks) depend on the loader.
pub fn loader_filter(kind: ProjectKind, loader: ModLoaderKind) -> Option<ModLoaderKind> {
    match kind {
        ProjectKind::Mod | ProjectKind::Modpack if loader != ModLoaderKind::Vanilla => Some(loader),
        _ => None,
    }
}

impl UiState {
    /// Opens the project page and starts loading its details and versions.
    pub fn open_project(&mut self, hit: CatalogHit) {
        let (source, project_id, kind) = (hit.source, hit.project_id.clone(), hit.project_kind);
        let request_id = self.project.begin(hit);
        if self
            .cmd_sender
            .send(UiWorkerCommand::LoadProject {
                request_id,
                source,
                project_id,
                kind,
            })
            .is_err()
        {
            self.project
                .apply(request_id, Err(WORKER_UNAVAILABLE.into()));
        }
    }

    /// Opens the install dialog for mods / resource packs / shaders. The default target is the
    /// currently open instance.
    pub fn open_install_content(&mut self, hit: CatalogHit) {
        let Some(id) = self.selected_instance_id.clone() else {
            self.status_message = Some(("Сначала выберите инстанс".to_string(), true));
            return;
        };
        self.install = Some(InstallDialog::new(hit, None, InstallTarget::Existing(id)));
        self.replan_install();
    }

    /// Opens the batch install dialog for all queued items of the active content kind.
    pub fn open_batch_install(&mut self) {
        let Some(id) = self.selected_instance_id.clone() else {
            self.status_message = Some(("Сначала выберите инстанс".to_string(), true));
            return;
        };
        let active_kind = self.catalog.tab.kind();
        let mut hits: Vec<CatalogHit> = self
            .catalog
            .batch_queue
            .iter()
            .filter(|h| h.project_kind == active_kind && h.project_kind != ProjectKind::Modpack)
            .cloned()
            .collect();
        if hits.is_empty() {
            if let Some(first_kind) = self
                .catalog
                .batch_queue
                .iter()
                .find(|h| h.project_kind != ProjectKind::Modpack)
                .map(|h| h.project_kind)
            {
                hits = self
                    .catalog
                    .batch_queue
                    .iter()
                    .filter(|h| h.project_kind == first_kind)
                    .cloned()
                    .collect();
            }
        }
        let Some(dialog) = InstallDialog::new_batch(hits, InstallTarget::Existing(id)) else {
            self.status_message = Some(("Очередь пакетной установки пуста".to_string(), true));
            return;
        };
        self.install = Some(dialog);
        self.replan_install();
    }

    /// Opens the confirmation dialog for creating a new instance from a modpack version.
    pub fn open_install_modpack(&mut self, hit: CatalogHit, version: ProjectVersion) {
        let name = hit.title.clone();
        self.install = Some(InstallDialog::new(
            hit,
            Some(version),
            InstallTarget::NewInstance { name },
        ));
        self.replan_install();
    }

    /// Starts importing a local `.mrpack` / CurseForge `.zip`: shows the confirmation dialog.
    pub fn import_local_pack(&mut self, path: std::path::PathBuf) {
        self.import_local_pack_with_name(path, None);
    }

    /// Starts importing a local `.mrpack` / CurseForge `.zip` with an optional pre-filled instance name.
    pub fn import_local_pack_with_name(
        &mut self,
        path: std::path::PathBuf,
        custom_name: Option<String>,
    ) {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if !(lower.ends_with(".mrpack") || lower.ends_with(".zip")) {
            self.status_message = Some((
                "Поддерживаются файлы .mrpack и .zip (CurseForge)".to_string(),
                true,
            ));
            return;
        }
        let stem = path
            .file_stem()
            .and_then(|n| n.to_str())
            .unwrap_or("Сборка")
            .to_string();
        let instance_name = custom_name
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| stem.clone());
        let hit = CatalogHit {
            source: if lower.ends_with(".zip") {
                mq_mods::CatalogSource::CurseForge
            } else {
                mq_mods::CatalogSource::Modrinth
            },
            project_id: String::new(),
            slug: stem.clone(),
            title: stem,
            description: String::new(),
            author: "Локальный файл".to_string(),
            downloads: 0,
            icon_url: None,
            project_kind: ProjectKind::Modpack,
            loaders: Vec::new(),
            game_versions: Vec::new(),
            latest_version: None,
        };
        self.install = Some(InstallDialog::new(
            hit,
            None,
            InstallTarget::NewInstance {
                name: instance_name,
            },
        ));
        if let Some(d) = self.install.as_mut() {
            d.local_archive = Some(path);
        }
        self.replan_install();
    }

    /// Starts looking for newer versions of the files installed in `id`.
    pub fn check_updates(&mut self, id: InstanceId) {
        let Some(inst) = self.instances.iter().find(|i| i.id == id) else {
            return;
        };
        let (mc_version, loader) = (inst.mc_version.clone(), inst.loader);
        self.updates.request_id += 1;
        self.updates.instance = Some(id.clone());
        self.updates.checking = true;
        self.updates.checked = false;
        self.updates.items.clear();
        self.updates.error = None;
        if self
            .cmd_sender
            .send(UiWorkerCommand::CheckUpdates {
                request_id: self.updates.request_id,
                instance_id: id,
                mc_version,
                loader,
            })
            .is_err()
        {
            self.updates.checking = false;
            self.updates.checked = true;
            self.updates.error = Some(WORKER_UNAVAILABLE.into());
        }
    }

    /// Updates one file from the last check; progress shows up in the downloads queue.
    pub fn apply_update(&mut self, index: usize) {
        let Some(id) = self.updates.instance.clone() else {
            return;
        };
        if index >= self.updates.items.len() {
            return;
        }
        let cand = self.updates.items.remove(index);
        let (job_id, _cancel) = self.jobs.push(
            format!("Обновление: {}", cand.new.filename),
            format!("Инстанс «{id}»"),
            1,
            None,
        );
        if let Err(err) = self.cmd_sender.send(UiWorkerCommand::ApplyUpdate {
            job_id,
            instance_id: id,
            candidate: Box::new(cand),
        }) {
            if let UiWorkerCommand::ApplyUpdate { candidate, .. } = err.0 {
                self.updates.items.insert(index, *candidate);
            }
            self.finish_job(job_id, Err(WORKER_UNAVAILABLE.into()));
        }
    }

    /// Changes the target instance of the open dialog and recomputes the plan.
    pub fn set_install_target(&mut self, id: InstanceId) {
        self.selected_instance_id = Some(id.clone());
        let _ = self.cmd_sender.send(UiWorkerCommand::ScanInstanceMods {
            instance_id: id.clone(),
        });
        if let Some(d) = self.install.as_mut() {
            d.target = InstallTarget::Existing(id);
            d.selected_optionals.clear();
        }
        self.replan_install();
    }

    /// Recomputes the dependency plan (or modpack preview) for the open dialog.
    pub fn replan_install(&mut self) {
        self.install_seq += 1;
        let request_id = self.install_seq;
        let Some(d) = self.install.as_mut() else {
            return;
        };
        d.request_id = request_id;
        d.loading = true;
        d.error = None;
        d.plan = None;

        if d.is_modpack() {
            d.preview = None;
            d.confirm_modpack = false;
            let command = if let Some(path) = d.local_archive.clone() {
                UiWorkerCommand::PreviewLocalPack { request_id, path }
            } else if let Some(version) = d.version.clone() {
                UiWorkerCommand::PrepareModpack {
                    request_id,
                    version,
                }
            } else {
                d.loading = false;
                d.error = Some("Не выбрана версия сборки".to_string());
                return;
            };
            if self.cmd_sender.send(command).is_err() {
                d.loading = false;
                d.error = Some(WORKER_UNAVAILABLE.into());
            }
            return;
        }

        let InstallTarget::Existing(id) = d.target.clone() else {
            d.loading = false;
            d.error = Some("Не выбран инстанс".to_string());
            return;
        };
        let (kind, source, project_id) =
            (d.hit.project_kind, d.hit.source, d.hit.project_id.clone());
        let extra_projects = d
            .batch_hits
            .iter()
            .map(|h| (h.source, h.project_id.clone()))
            .collect();
        let selected: BTreeSet<String> = d.selected_optionals.clone();
        let Some(inst) = self.instances.iter().find(|i| i.id == id) else {
            d.loading = false;
            d.error = Some("Инстанс не найден".to_string());
            return;
        };
        if let Some(error) = catalog_target_error(kind, inst.loader) {
            d.loading = false;
            d.error = Some(error.into());
            return;
        }
        let req = PlanRequest {
            source,
            project_id,
            extra_projects,
            mc_version: inst.mc_version.clone(),
            loader: loader_filter(kind, inst.loader),
            kind,
            selected_optionals: selected,
            instance_dir: Some(self.paths.instance_dir(id.as_str())),
        };
        if self
            .cmd_sender
            .send(UiWorkerCommand::PlanInstall { request_id, req })
            .is_err()
        {
            d.loading = false;
            d.error = Some(WORKER_UNAVAILABLE.into());
        }
    }

    /// Confirms the dialog: queues a job (and opens the manual dialog for blocked files).
    pub fn confirm_install(&mut self) {
        let Some(d) = self.install.as_ref() else {
            return;
        };
        if !d.can_confirm() {
            return;
        }
        if let InstallTarget::Existing(id) = &d.target {
            let error = match self.instances.iter().find(|i| &i.id == id) {
                Some(inst) => catalog_target_error(d.hit.project_kind, inst.loader),
                None => Some("Инстанс не найден. Выберите другой инстанс."),
            };
            if let Some(error) = error {
                if let Some(d) = self.install.as_mut() {
                    d.error = Some(error.into());
                    d.plan = None;
                }
                return;
            }
        }
        let d = self.install.take().expect("checked above");

        if d.is_modpack() {
            let (Some(preview), InstallTarget::NewInstance { name }) = (d.preview, d.target) else {
                return;
            };
            let name = if name.trim().is_empty() {
                d.hit.title.clone()
            } else {
                name
            };
            let retry = RetrySpec::Modpack {
                instance_name: name.clone(),
                preview: preview.clone(),
            };
            let (job_id, cancel) = self.jobs.push(
                d.hit.title.clone(),
                format!("Новый инстанс «{name}»"),
                preview.file_count,
                Some(retry),
            );
            if self
                .cmd_sender
                .send(UiWorkerCommand::StartModpackJob {
                    job_id,
                    cancel,
                    instance_name: name,
                    preview,
                })
                .is_err()
            {
                self.finish_job(job_id, Err(WORKER_UNAVAILABLE.into()));
            }
            return;
        }

        let is_batch = d.is_batch();
        let total_selected = 1 + d.batch_hits.len();
        let queued_keys: Vec<(mq_mods::CatalogSource, String)> = std::iter::once(&d.hit)
            .chain(d.batch_hits.iter())
            .map(|h| (h.source, h.project_id.clone()))
            .collect();
        let (Some(plan), InstallTarget::Existing(instance_id)) = (d.plan, d.target) else {
            return;
        };
        // A confirmed plan is now represented by jobs (including retry specs) or
        // a manual-download dialog. Only now remove its selected projects from the queue.
        self.catalog
            .remove_queued(queued_keys.iter().map(|(src, pid)| (*src, pid.as_str())));
        let kind = d.hit.project_kind;
        let fallback_source = d.hit.source;
        let sources_map = d.sources;
        let (blocked_dl, downloads): (Vec<_>, Vec<_>) = plan
            .downloads
            .into_iter()
            .partition(mq_mods::ResolvedModDownload::is_download_blocked);
        let blocked = plan.blocked_downloads;
        if downloads.is_empty() {
            // Nothing can be fetched automatically: go straight to the manual dialog.
            if !blocked.is_empty() {
                self.open_manual_dialog(&instance_id, blocked);
            } else if !blocked_dl.is_empty() {
                self.status_message = Some(("Нет данных для ручной загрузки".into(), true));
            }
            return;
        }

        let mut modrinth_downloads = Vec::new();
        let mut curseforge_downloads = Vec::new();
        for dl in downloads {
            let src = sources_map
                .get(&dl.project_id)
                .copied()
                .unwrap_or(fallback_source);
            match src {
                mq_mods::CatalogSource::Modrinth => modrinth_downloads.push(dl),
                mq_mods::CatalogSource::CurseForge => curseforge_downloads.push(dl),
            }
        }

        let groups = [
            (mq_mods::CatalogSource::Modrinth, modrinth_downloads),
            (mq_mods::CatalogSource::CurseForge, curseforge_downloads),
        ];
        let active_groups = groups.iter().filter(|(_, list)| !list.is_empty()).count();
        let mut first_group = true;
        for (source, src_downloads) in groups {
            if src_downloads.is_empty() {
                continue;
            }
            let group_blocked = if first_group {
                first_group = false;
                blocked.clone()
            } else {
                Vec::new()
            };
            let job_title = if is_batch {
                if active_groups > 1 {
                    let src_label = match source {
                        mq_mods::CatalogSource::Modrinth => "Modrinth",
                        mq_mods::CatalogSource::CurseForge => "CurseForge",
                    };
                    format!("Пакетная установка ({total_selected}, {src_label})")
                } else {
                    format!("Пакетная установка ({total_selected})")
                }
            } else {
                d.hit.title.clone()
            };
            let retry = RetrySpec::Content {
                instance_id: instance_id.clone(),
                kind,
                source,
                downloads: src_downloads.clone(),
                blocked: group_blocked.clone(),
            };
            let (job_id, cancel) = self.jobs.push(
                job_title,
                format!("Инстанс «{instance_id}»"),
                src_downloads.len(),
                Some(retry),
            );
            if self
                .cmd_sender
                .send(UiWorkerCommand::StartContentJob {
                    job_id,
                    cancel,
                    instance_id: instance_id.clone(),
                    kind,
                    source,
                    downloads: src_downloads,
                    blocked: group_blocked,
                })
                .is_err()
            {
                self.finish_job(job_id, Err(WORKER_UNAVAILABLE.into()));
            }
        }
    }

    /// Requests cancellation of a running job.
    pub fn cancel_job(&mut self, job_id: u64) {
        if let Some(j) = self.jobs.get_mut(job_id) {
            j.request_cancel();
            if j.is_active() {
                j.stage_label = Some("Отмена...".to_string());
            }
        }
    }

    /// Restarts a failed or cancelled job.
    pub fn retry_job(&mut self, job_id: u64) {
        let Some((cancel, spec)) = self.jobs.restart(job_id) else {
            return;
        };
        let cmd = match spec {
            RetrySpec::Content {
                instance_id,
                kind,
                source,
                downloads,
                blocked,
            } => UiWorkerCommand::StartContentJob {
                job_id,
                cancel,
                instance_id,
                kind,
                source,
                downloads,
                blocked,
            },
            RetrySpec::Modpack {
                instance_name,
                preview,
            } => UiWorkerCommand::StartModpackJob {
                job_id,
                cancel,
                instance_name,
                preview,
            },
        };
        if self.cmd_sender.send(cmd).is_err() {
            self.finish_job(job_id, Err(WORKER_UNAVAILABLE.into()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog_flow::JobStatus;
    use mq_mods::{CatalogSource, DependencyResolutionPlan, ResolvedModDownload};
    use mq_sched::ComputePool;
    use std::sync::Arc;

    fn state() -> (UiState, tempfile::TempDir) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = mq_core::MqPaths::with_root(tmp.path().to_path_buf());
        let st = UiState::new(
            paths,
            mq_core::AppConfig::default(),
            Arc::new(ComputePool::new(1)),
        )
        .unwrap();
        (st, tmp)
    }

    #[test]
    fn import_rejects_unknown_extension_and_opens_dialog_for_packs() {
        let (mut st, _t) = state();
        st.import_local_pack("/tmp/evil.exe".into());
        assert!(st.install.is_none());
        assert!(st.status_message.as_ref().is_some_and(|m| m.1));
        st.import_local_pack("/tmp/Pack.mrpack".into());
        let d = st.install.as_ref().expect("dialog");
        assert!(d.loading && d.is_modpack());
        assert_eq!(
            d.target,
            InstallTarget::NewInstance {
                name: "Pack".into()
            }
        );
    }

    fn hit(kind: ProjectKind) -> CatalogHit {
        CatalogHit {
            source: CatalogSource::Modrinth,
            project_id: "AANobbMI".into(),
            slug: "sodium".into(),
            title: "Sodium".into(),
            description: String::new(),
            author: String::new(),
            downloads: 0,
            icon_url: None,
            project_kind: kind,
            loaders: vec![],
            game_versions: vec![],
            latest_version: None,
        }
    }

    fn dl(name: &str, url: &str) -> ResolvedModDownload {
        ResolvedModDownload {
            project_id: name.into(),
            version_id: "v".into(),
            filename: format!("{name}.jar"),
            url: url.into(),
            size: 10,
            sha1: None,
            sha512: None,
            is_dependency: false,
        }
    }

    #[test]
    fn local_archive_retry_preserves_origin_and_instance_name() {
        let (mut st, _t) = state();
        let path = std::path::PathBuf::from("/tmp/Pack.mrpack");
        st.import_local_pack_with_name(path.clone(), Some(" Custom ".into()));
        let old_id = match st.cmd_receiver.try_recv().unwrap() {
            UiWorkerCommand::PreviewLocalPack {
                request_id,
                path: sent,
            } => {
                assert_eq!(sent, path);
                request_id
            }
            _ => panic!("expected PreviewLocalPack"),
        };
        let d = st.install.as_mut().unwrap();
        d.loading = false;
        d.error = Some("Temporary error".into());
        st.replan_install();
        let d = st.install.as_ref().unwrap();
        assert!(d.loading && d.error.is_none() && d.request_id > old_id);
        assert_eq!(
            d.target,
            InstallTarget::NewInstance {
                name: "Custom".into()
            }
        );
        assert_eq!(d.local_archive.as_ref(), Some(&path));
        assert!(matches!(
            st.cmd_receiver.try_recv().unwrap(),
            UiWorkerCommand::PreviewLocalPack { request_id, path: sent }
                if request_id == d.request_id && sent == path
        ));
    }

    #[test]
    fn disconnected_worker_does_not_leave_failed_tasks_loading() {
        let (mut st, _t) = state();
        let inst = st
            .instance_mgr
            .create_instance("Test", "1.21.4", ModLoaderKind::Fabric, None)
            .unwrap();
        st.instances.push(inst.clone());
        st.selected_instance_id = Some(inst.id.clone());
        let (tx, rx) = flume::unbounded();
        drop(rx);
        st.cmd_sender = tx;
        st.open_project(hit(ProjectKind::Mod));
        assert!(!st.project.loading && st.project.error.is_some());
        st.open_install_content(hit(ProjectKind::Mod));
        assert!(st
            .install
            .as_ref()
            .is_some_and(|d| !d.loading && d.error.is_some()));
        st.check_updates(inst.id);
        assert!(!st.updates.checking && st.updates.checked && st.updates.error.is_some());
        st.import_local_pack("/tmp/P.mrpack".into());
        assert!(st
            .install
            .as_ref()
            .is_some_and(|d| !d.loading && d.error.is_some()));
    }

    #[test]
    fn install_send_failure_keeps_a_retryable_failed_job() {
        let (mut st, _t) = state();
        let inst = st
            .instance_mgr
            .create_instance("Test", "1.21.4", ModLoaderKind::Fabric, None)
            .unwrap();
        st.instances.push(inst.clone());
        st.selected_instance_id = Some(inst.id);
        st.open_install_content(hit(ProjectKind::Mod));
        let d = st.install.as_mut().unwrap();
        d.loading = false;
        d.plan = Some(DependencyResolutionPlan {
            downloads: vec![dl("a", "https://cdn.modrinth.com/a.jar")],
            ..Default::default()
        });
        let (tx, rx) = flume::unbounded();
        drop(rx);
        st.cmd_sender = tx;
        st.confirm_install();
        let j = &st.jobs.jobs[0];
        assert!(matches!(j.status, JobStatus::Failed(_)) && j.retry.is_some());
        let id = j.id;
        st.retry_job(id);
        assert!(matches!(st.jobs.jobs[0].status, JobStatus::Failed(_)));
    }

    #[test]
    fn loader_filter_only_for_mods_and_packs() {
        assert_eq!(
            loader_filter(ProjectKind::Mod, ModLoaderKind::Fabric),
            Some(ModLoaderKind::Fabric)
        );
        assert_eq!(
            loader_filter(ProjectKind::Shader, ModLoaderKind::Fabric),
            None
        );
        assert_eq!(
            loader_filter(ProjectKind::Mod, ModLoaderKind::Vanilla),
            None
        );
    }

    #[test]
    fn vanilla_target_blocks_catalog_mods_but_allows_pack_and_shader_plans() {
        let (mut st, _t) = state();
        let vanilla = st
            .instance_mgr
            .create_instance("Plain", "1.21.4", ModLoaderKind::Vanilla, None)
            .unwrap();
        let fabric = st
            .instance_mgr
            .create_instance("Fabric", "1.21.4", ModLoaderKind::Fabric, None)
            .unwrap();
        let forge = st
            .instance_mgr
            .create_instance("Forge", "1.21.4", ModLoaderKind::Forge, None)
            .unwrap();
        st.instances
            .extend([vanilla.clone(), fabric.clone(), forge.clone()]);
        st.selected_instance_id = Some(vanilla.id.clone());
        st.open_install_content(hit(ProjectKind::Mod));
        assert!(st.install.as_ref().is_some_and(|d| !d.loading
            && !d.can_confirm()
            && d.error.as_deref() == Some(VANILLA_MOD_UNSUPPORTED)));
        assert!(st.cmd_receiver.try_recv().is_err());

        // Switching targets uses the normal replan flow; browsing remains unchanged.
        for id in [&fabric.id, &forge.id] {
            st.set_install_target(id.clone());
            assert!(matches!(st.cmd_receiver.try_recv().unwrap(),
                UiWorkerCommand::ScanInstanceMods { instance_id } if &instance_id == id));
            assert!(matches!(st.cmd_receiver.try_recv().unwrap(),
                UiWorkerCommand::PlanInstall { req, .. } if req.kind == ProjectKind::Mod && req.loader.is_some()));
        }
        for kind in [ProjectKind::ResourcePack, ProjectKind::Shader] {
            st.open_install_content(hit(kind));
            assert!(matches!(st.cmd_receiver.try_recv().unwrap(),
                UiWorkerCommand::PlanInstall { req, .. } if req.kind == kind && req.loader.is_none()));
        }
    }

    #[test]
    fn open_install_without_instance_reports_error() {
        let (mut st, _t) = state();
        st.selected_instance_id = None;
        st.open_install_content(hit(ProjectKind::Mod));
        assert!(st.install.is_none());
        assert!(st.status_message.as_ref().is_some_and(|(_, err)| *err));
    }

    #[test]
    fn install_flow_sends_plan_then_job_and_skips_blocked() {
        let (mut st, _t) = state();
        let inst = st
            .instance_mgr
            .create_instance("Test", "1.21.4", ModLoaderKind::Fabric, None)
            .unwrap();
        st.instances = st.instance_mgr.list_instances().unwrap();
        st.selected_instance_id = Some(inst.id.clone());

        st.open_install_content(hit(ProjectKind::Mod));
        match st.cmd_receiver.try_recv().unwrap() {
            UiWorkerCommand::PlanInstall { req, request_id } => {
                assert_eq!(req.mc_version, "1.21.4");
                assert_eq!(req.loader, Some(ModLoaderKind::Fabric));
                assert_eq!(request_id, st.install.as_ref().unwrap().request_id);
            }
            _ => panic!("expected PlanInstall"),
        }
        assert!(
            !st.install.as_ref().unwrap().can_confirm(),
            "plan not ready"
        );

        // plan arrives: one downloadable file, one blocked
        let d = st.install.as_mut().unwrap();
        d.loading = false;
        d.plan = Some(DependencyResolutionPlan {
            downloads: vec![
                dl("dep", "https://cdn.modrinth.com/dep.jar"),
                dl("blocked", ""),
            ],
            ..Default::default()
        });
        st.confirm_install();
        assert!(st.install.is_none());
        match st.cmd_receiver.try_recv().unwrap() {
            UiWorkerCommand::StartContentJob {
                downloads,
                instance_id,
                ..
            } => {
                assert_eq!(downloads.len(), 1);
                assert_eq!(downloads[0].project_id, "dep");
                assert_eq!(instance_id, inst.id);
            }
            _ => panic!("expected StartContentJob"),
        }
        assert_eq!(st.jobs.jobs.len(), 1);
        assert_eq!(st.jobs.jobs[0].total_files, 1);
    }

    #[test]
    fn cancel_and_retry_job() {
        let (mut st, _t) = state();
        let inst = st
            .instance_mgr
            .create_instance("Test", "1.21.4", ModLoaderKind::Fabric, None)
            .unwrap();
        let spec = RetrySpec::Content {
            instance_id: inst.id.clone(),
            kind: ProjectKind::Mod,
            source: CatalogSource::Modrinth,
            downloads: vec![dl("a", "https://cdn.modrinth.com/a.jar")],
            blocked: vec![],
        };
        let (id, _) = st.jobs.push("A".into(), "t".into(), 1, Some(spec));
        st.cancel_job(id);
        st.finish_job(id, Err("Отменено".into()));
        assert_eq!(st.jobs.jobs[0].status, JobStatus::Cancelled);
        st.retry_job(id);
        assert_eq!(st.jobs.jobs[0].status, JobStatus::Running);
        assert!(matches!(
            st.cmd_receiver.try_recv().unwrap(),
            UiWorkerCommand::StartContentJob { .. }
        ));
    }

    #[test]
    fn all_blocked_opens_manual_dialog_without_job() {
        let (mut st, _t) = state();
        let inst = st
            .instance_mgr
            .create_instance("Test", "1.21.4", ModLoaderKind::Fabric, None)
            .unwrap();
        st.instances = st.instance_mgr.list_instances().unwrap();
        st.selected_instance_id = Some(inst.id.clone());
        st.open_install_content(hit(ProjectKind::Mod));
        let _ = st.cmd_receiver.try_recv();
        let blocked = mq_mods::BlockedDownload {
            project_id: "1".into(),
            file_id: "2".into(),
            project_title: "T".into(),
            filename: "x.jar".into(),
            webpage_url: "https://www.curseforge.com/minecraft/mc-mods/x/download/2".into(),
            expected_size: 0,
            expected_sha1: None,
            expected_fingerprint: None,
            target_rel_path: "mods/x.jar".into(),
        };
        let d = st.install.as_mut().unwrap();
        d.loading = false;
        d.plan = Some(DependencyResolutionPlan {
            downloads: vec![],
            blocked_downloads: vec![blocked],
            ..Default::default()
        });
        assert!(st.install.as_ref().unwrap().can_confirm());
        st.confirm_install();
        assert!(st.jobs.jobs.is_empty());
        assert!(st.manual.open);
        assert_eq!(st.manual.remaining(), 1);
        assert!(st.manual_watcher.is_some());
    }

    #[test]
    fn batch_install_plans_extra_projects_and_clears_queue() {
        let (mut st, _t) = state();
        let inst = st
            .instance_mgr
            .create_instance("Batch", "1.21.4", ModLoaderKind::Fabric, None)
            .unwrap();
        st.instances = st.instance_mgr.list_instances().unwrap();
        st.selected_instance_id = Some(inst.id.clone());

        let mut h1 = hit(ProjectKind::Mod);
        h1.project_id = "mod-a".into();
        h1.title = "Mod A".into();
        let mut h2 = hit(ProjectKind::Mod);
        h2.project_id = "mod-b".into();
        h2.title = "Mod B".into();

        st.catalog.toggle_queue(h1);
        st.catalog.toggle_queue(h2);
        st.open_batch_install();

        let d = st.install.as_ref().expect("batch install dialog");
        assert!(d.is_batch());
        assert_eq!(d.batch_hits.len(), 1);

        match st.cmd_receiver.try_recv().unwrap() {
            UiWorkerCommand::PlanInstall { req, .. } => {
                assert_eq!(req.project_id, "mod-a");
                assert_eq!(
                    req.extra_projects,
                    vec![(CatalogSource::Modrinth, "mod-b".into())]
                );
            }
            other => panic!(
                "expected PlanInstall, got {:?}",
                std::mem::discriminant(&other)
            ),
        }

        let mut dep = dl("dep-api", "https://cdn.modrinth.com/dep-api.jar");
        dep.project_id = "dep-api".into();
        dep.is_dependency = true;
        let mut d_a = dl("mod-a", "https://cdn.modrinth.com/mod-a.jar");
        d_a.project_id = "mod-a".into();
        d_a.is_dependency = false;
        let mut d_b = dl("mod-b", "https://cdn.modrinth.com/mod-b.jar");
        d_b.project_id = "mod-b".into();
        d_b.is_dependency = false;

        let d = st.install.as_mut().unwrap();
        d.loading = false;
        d.plan = Some(DependencyResolutionPlan {
            downloads: vec![dep, d_a, d_b],
            ..Default::default()
        });
        st.confirm_install();

        assert!(st.catalog.batch_queue.is_empty());
        assert_eq!(st.jobs.jobs.len(), 1);
        assert_eq!(st.jobs.jobs[0].total_files, 3);
        assert!(matches!(
            st.cmd_receiver.try_recv().unwrap(),
            UiWorkerCommand::StartContentJob { .. }
        ));
    }
}
