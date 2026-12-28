#![deny(clippy::await_holding_lock)]
//! Local content file manager: 1-click enable/disable, deletion, batch installation
//! of mods, resourcepacks, and shaderpacks into `<instance>/{mods,resourcepacks,shaderpacks}/`
//! with HTTPS host allowlist enforcement, dual SHA-1/SHA-512 verification, and
//! 1-click updates with `.bak` backup and automatic rollback on failure.

use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use mq_core::fs_util::{remove_file_with_retry, rename_with_retry};
use mq_core::{resolve_safe_path, MqError, MqPaths, MqResult, Sha1Digest, Sha512Digest};
use mq_net::{DownloadSpec, NetEngine};
use mq_sched::{CancelEpoch, ComputePool, EpochGuard};
use sha1::{Digest as _, Sha1};
use sha2::Sha512;

use crate::curseforge::{expand_curseforge_cdn_urls, is_allowed_curseforge_download_url};
use crate::lockfile::{content_commit_mutex, content_root, ModLockEntry, ModLockFile};
use crate::models::{LockSource, ProjectKind, ResolvedModDownload};
use crate::modrinth::is_allowed_modrinth_download_url;
use crate::zip_safe::{stream_hash_file_sha1_sha512, verify_file_sha1_and_sha512};

/// Returns the target directory inside `instance_dir` for the given [`ProjectKind`]:
/// - [`ProjectKind::Mod`] -> `<instance_dir>/mods`
/// - [`ProjectKind::ResourcePack`] -> `<instance_dir>/resourcepacks`
/// - [`ProjectKind::Shader`] -> `<instance_dir>/shaderpacks`
/// - [`ProjectKind::Modpack`] -> `<instance_dir>`
pub fn content_target_dir(instance_dir: &Path, kind: ProjectKind) -> PathBuf {
    let sub = kind.target_subfolder();
    if sub.is_empty() {
        instance_dir.to_path_buf()
    } else {
        instance_dir.join(sub)
    }
}

/// Checks whether `raw_url` points to an allowed Modrinth or CurseForge HTTPS download host
/// (or `http://127.0.0.1` / `http://localhost` for local mock servers in integration tests).
pub fn is_allowed_content_download_url(raw_url: &str) -> bool {
    is_allowed_modrinth_download_url(raw_url) || is_allowed_curseforge_download_url(raw_url)
}

/// Validates that `raw_url` is non-empty and points to an allowed HTTPS download host.
pub fn validate_content_download_url(raw_url: &str) -> MqResult<()> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(MqError::Network(
            "Скачивание файла заблокировано автором (downloadUrl пуст); требуется ручная загрузка"
                .to_owned(),
        ));
    }
    if !is_allowed_content_download_url(trimmed) {
        return Err(MqError::Network(format!(
            "Запрещённый хост или небезопасная схема URL для скачивания контента: '{trimmed}'"
        )));
    }
    Ok(())
}

/// Toggles a mod or content pack between active (`.jar` / `.zip`) and disabled (`.jar.disabled` / `.zip.disabled`) by renaming it.
pub fn toggle_mod(mods_dir: &Path, file_name: &str) -> MqResult<PathBuf> {
    let mutex = content_commit_mutex(content_root(mods_dir));
    let _guard = mutex.lock().unwrap_or_else(|poison| poison.into_inner());
    let safe_src = resolve_safe_path(mods_dir, file_name)?;
    if !safe_src.exists() {
        return Err(MqError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("mod file not found: {file_name}"),
        )));
    }

    let lower = file_name.to_ascii_lowercase();
    let target_name = if lower.ends_with(".jar.disabled") || lower.ends_with(".zip.disabled") {
        let strip_len = ".disabled".len();
        file_name[..file_name.len() - strip_len].to_string()
    } else if lower.ends_with(".jar") || lower.ends_with(".zip") {
        format!("{file_name}.disabled")
    } else {
        return Err(MqError::Internal(format!(
            "file '{file_name}' is not a recognized content file (must end in .jar/.zip or .disabled)"
        )));
    };

    let safe_dst = resolve_safe_path(mods_dir, &target_name)?;
    // rename_with_retry performs rollback-safe replacement; don't pre-delete.
    rename_with_retry(&safe_src, &safe_dst)?;
    Ok(safe_dst)
}

/// Deletes a mod or content pack file safely from the target directory.
pub fn delete_mod(mods_dir: &Path, file_name: &str) -> MqResult<()> {
    let mutex = content_commit_mutex(content_root(mods_dir));
    let _guard = mutex.lock().unwrap_or_else(|poison| poison.into_inner());
    delete_mod_unlocked(mods_dir, file_name)
}
fn delete_mod_unlocked(mods_dir: &Path, file_name: &str) -> MqResult<()> {
    let safe_path = resolve_safe_path(mods_dir, file_name)?;
    if safe_path.exists() {
        remove_file_with_retry(&safe_path)?;
    }
    Ok(())
}

/// Deletes a mod from `<instance_dir>/mods`, removes its entry from `.mq-lock.json`,
/// and returns the filenames of any dependency mods that are no longer required by
/// any explicitly installed mod.
pub fn delete_mod_and_find_orphans(instance_dir: &Path, file_name: &str) -> MqResult<Vec<String>> {
    let mutex = content_commit_mutex(instance_dir);
    let _guard = mutex.lock().unwrap_or_else(|poison| poison.into_inner());
    let mods_dir = instance_dir.join("mods");
    delete_mod_unlocked(&mods_dir, file_name)?;

    let mut lock = ModLockFile::load_for_instance(instance_dir);
    let mods_lock = ModLockFile::load_or_default(&mods_dir);
    let key_to_remove = lock
        .find_by_filename(file_name)
        .or_else(|| mods_lock.find_by_filename(file_name))
        .map(|(k, _)| k.clone());
    let mut changed = false;
    if let Some(ref key) = key_to_remove {
        lock.remove_entry(key);
        changed = true;
    }
    if changed
        || instance_dir.join(crate::lockfile::LOCKFILE_NAME).is_file()
        || mods_dir.join(crate::lockfile::LOCKFILE_NAME).is_file()
    {
        lock.save_for_instance(instance_dir).map_err(|e| {
            MqError::Internal(format!("Не удалось сохранить сведения о модах: {e}"))
        })?;
    }

    let orphans = lock
        .find_unused_dependencies()
        .into_iter()
        .filter_map(|k| lock.entries.get(&k).map(|e| e.filename.clone()))
        .collect();
    Ok(orphans)
}

/// Downloads and installs resolved mods and dependencies into `mods_dir` via CAS hardlinks,
/// validating allowed download hosts and SHA-1/SHA-512 hashes.
pub async fn install_resolved_mods(
    downloads: &[ResolvedModDownload],
    mods_dir: &Path,
    paths: &MqPaths,
    net: &NetEngine,
    epoch_guard: &EpochGuard,
) -> MqResult<Vec<PathBuf>> {
    install_resolved_To_dir(
        downloads,
        mods_dir,
        None,
        ProjectKind::Mod,
        LockSource::Modrinth,
        paths,
        net,
        epoch_guard,
    )
    .await
}

/// Downloads and installs resolved content (`Mod`, `ResourcePack`, `Shader`) into the appropriate
/// subfolder of `instance_dir` (`mods/`, `resourcepacks/`, `shaderpacks/`), verifying allowed HTTPS
/// hosts and SHA-1/SHA-512 digests and recording entries in `.mq-lock.json`.
pub async fn install_resolved_content(
    downloads: &[ResolvedModDownload],
    instance_dir: &Path,
    kind: ProjectKind,
    source: LockSource,
    paths: &MqPaths,
    net: &NetEngine,
    epoch_guard: &EpochGuard,
) -> MqResult<Vec<PathBuf>> {
    let target_dir = content_target_dir(instance_dir, kind);
    install_resolved_To_dir(
        downloads,
        &target_dir,
        Some(instance_dir),
        kind,
        source,
        paths,
        net,
        epoch_guard,
    )
    .await
}

#[allow(non_snake_case)]
async fn install_resolved_To_dir(
    downloads: &[ResolvedModDownload],
    target_dir: &Path,
    instance_dir: Option<&Path>,
    kind: ProjectKind,
    source: LockSource,
    paths: &MqPaths,
    net: &NetEngine,
    epoch_guard: &EpochGuard,
) -> MqResult<Vec<PathBuf>> {
    fs::create_dir_all(target_dir)?;

    for d in downloads {
        validate_content_download_url(&d.url)?;
    }

    // A URL without SHA-1 has no CAS address. Use an isolated staging directory
    // rather than writing an uncommitted network response over live game files.
    let staging = tempfile::Builder::new()
        .prefix(".mq-content-")
        .tempdir_in(target_dir)?;
    let mut download_specs = Vec::with_capacity(downloads.len());
    let mut destinations = Vec::with_capacity(downloads.len());

    for (index, d) in downloads.iter().enumerate() {
        let dest_file = resolve_safe_path(target_dir, &d.filename)?;

        let cas_blob = if let Some(sha1) = d.sha1 {
            paths.cas_sha1_path(&sha1.to_hex())
        } else {
            staging.path().join(format!("{index}.download"))
        };

        download_specs.push(DownloadSpec {
            id: format!("{}_{}_{}", kind, d.project_id, d.version_id),
            urls: expand_curseforge_cdn_urls(&d.url),
            dest_path: cas_blob.clone(),
            expected_sha1: d.sha1,
            expected_sha512: d.sha512,
            expected_size: if d.size > 0 { Some(d.size) } else { None },
        });

        destinations.push((d, cas_blob, dest_file));
    }

    // Execute downloads in parallel
    net.download_batch(download_specs, "install_mods", epoch_guard)
        .await?;

    let mutex = content_commit_mutex(instance_dir.unwrap_or_else(|| content_root(target_dir)));
    let _guard = mutex.lock().unwrap_or_else(|poison| poison.into_inner());
    epoch_guard
        .check()
        .map_err(|e| MqError::Cancelled { epoch: e.epoch })?;

    let root_project_ids: Vec<String> = downloads
        .iter()
        .filter(|d| !d.is_dependency)
        .map(|d| d.project_id.clone())
        .collect();

    let mut lock = ModLockFile::load_or_default(target_dir);
    let mut installed_paths = Vec::with_capacity(downloads.len());

    for (d, cas_blob, dest_file) in destinations {
        if cas_blob != dest_file {
            // Rollback-safe staged placement; never pre-delete the old file.
            mq_core::platform::link_or_copy(&cas_blob, &dest_file)?;
        }

        if let Err(err) = verify_file_sha1_and_sha512(&dest_file, &d.filename, d.sha1, d.sha512) {
            let _ = remove_file_with_retry(&dest_file);
            return Err(err);
        }

        let (actual_sha1, actual_sha512, _) = stream_hash_file_sha1_sha512(&dest_file)?;
        let existing = lock.entries.get(&d.project_id).cloned();
        let installed_as_dependency = existing
            .as_ref()
            .map(|e| e.installed_as_dependency && d.is_dependency)
            .unwrap_or(d.is_dependency);
        let mut required_by = existing.map(|e| e.required_by).unwrap_or_default();
        if d.is_dependency {
            for root_id in &root_project_ids {
                if root_id != &d.project_id && !required_by.contains(root_id) {
                    required_by.push(root_id.clone());
                }
            }
        }

        lock.record_install(
            d.project_id.clone(),
            ModLockEntry {
                source,
                project_id: d.project_id.clone(),
                version_id: d.version_id.clone(),
                file_id: Some(d.version_id.clone()),
                filename: d.filename.clone(),
                sha1: Some(actual_sha1.to_hex()),
                sha512: actual_sha512.to_hex(),
                installed_as_dependency,
                required_by,
                kind,
            },
        );

        installed_paths.push(dest_file);
    }

    lock.save(target_dir).map_err(|e| {
        MqError::Internal(format!("Не удалось сохранить сведения об установке: {e}"))
    })?;
    if let Some(instance_dir) = instance_dir {
        let mut inst_lock = ModLockFile::load_for_instance(instance_dir);
        for (key, entry) in lock.entries {
            inst_lock.record_install(key, entry);
        }
        inst_lock.save_for_instance(instance_dir).map_err(|e| {
            MqError::Internal(format!("Не удалось сохранить сведения об инстансе: {e}"))
        })?;
    }
    Ok(installed_paths)
}

/// Atomically updates an installed content file in `target_dir` using a `.bak` backup file
/// and automatic rollback if `writer` or SHA-1/SHA-512 verification fails.
pub fn update_file_with_backup_rollback<F>(
    target_dir: &Path,
    old_file_name: &str,
    new_file_name: &str,
    expected_sha1: Option<&Sha1Digest>,
    expected_sha512: Option<&Sha512Digest>,
    writer: F,
) -> MqResult<PathBuf>
where
    F: FnOnce(&Path) -> MqResult<()>,
{
    let old_path = resolve_safe_path(target_dir, old_file_name)?;
    if !old_path.exists() {
        return Err(MqError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Исходный файл для обновления не найден: {old_file_name}"),
        )));
    }

    let new_path = resolve_safe_path(target_dir, new_file_name)?;
    let bak_name = format!("{old_file_name}.bak");
    let bak_path = resolve_safe_path(target_dir, &bak_name)?;

    if bak_path.exists() {
        let _ = remove_file_with_retry(&bak_path);
    }

    // 1. Move old file to `<old_file_name>.bak`
    rename_with_retry(&old_path, &bak_path)?;

    // 2. Write new file and verify hashes
    let write_and_verify = (|| -> MqResult<()> {
        writer(&new_path)?;
        if !new_path.exists() {
            return Err(MqError::Internal(format!(
                "Новый файл '{}' не был создан при обновлении",
                new_file_name
            )));
        }
        verify_file_sha1_and_sha512(
            &new_path,
            new_file_name,
            expected_sha1.copied(),
            expected_sha512.copied(),
        )?;
        Ok(())
    })();

    match write_and_verify {
        Ok(()) => {
            // 3a. Success: remove `.bak`
            let _ = remove_file_with_retry(&bak_path);
            Ok(new_path)
        }
        Err(err) => {
            // 3b. Rollback: remove broken new file and restore `.bak` -> `old_path`
            if new_path.exists() {
                let _ = remove_file_with_retry(&new_path);
            }
            if bak_path.exists() {
                let _ = rename_with_retry(&bak_path, &old_path);
            }
            Err(err)
        }
    }
}

/// Performs a 1-click update of an installed content file (`old_file_name`) to `new_download`
/// inside `target_dir`. Stage the cancellable download first; only then create
/// `<old_file_name>.bak` during the synchronous, rollback-safe commit.
#[allow(clippy::too_many_arguments)]
pub async fn update_installed_content(
    target_dir: &Path,
    old_file_name: &str,
    new_download: &ResolvedModDownload,
    kind: ProjectKind,
    source: LockSource,
    paths: &MqPaths,
    net: &NetEngine,
    epoch_guard: &EpochGuard,
) -> MqResult<PathBuf> {
    let old_path = resolve_safe_path(target_dir, old_file_name)?;
    if !old_path.is_file() {
        return Err(MqError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("Исходный файл для обновления не найден: {old_file_name}"),
        )));
    }
    resolve_safe_path(target_dir, &new_download.filename)?;
    validate_content_download_url(&new_download.url)?;
    // Keep the live old file in place throughout the cancellable async download.
    let staging = tempfile::Builder::new()
        .prefix(".mq-update-")
        .tempdir_in(target_dir)?;
    let cas_blob = if let Some(sha1) = new_download.sha1 {
        paths.cas_sha1_path(&sha1.to_hex())
    } else {
        staging.path().join("update.download")
    };
    let spec = DownloadSpec {
        id: format!(
            "update_{}_{}_{}",
            kind, new_download.project_id, new_download.version_id
        ),
        urls: expand_curseforge_cdn_urls(&new_download.url),
        dest_path: cas_blob.clone(),
        expected_sha1: new_download.sha1,
        expected_sha512: new_download.sha512,
        expected_size: (new_download.size > 0).then_some(new_download.size),
    };
    net.download_batch(vec![spec], "update_content", epoch_guard)
        .await?;
    let mutex = content_commit_mutex(content_root(target_dir));
    let _guard = mutex.lock().unwrap_or_else(|poison| poison.into_inner());
    epoch_guard
        .check()
        .map_err(|e| MqError::Cancelled { epoch: e.epoch })?;
    let new_path = resolve_safe_path(target_dir, &new_download.filename)?;
    // Never replace an unrelated existing file just because a filename from
    // the catalog collides; the in-place update case remains supported.
    if new_path != old_path && new_path.exists() {
        return Err(MqError::Internal(format!(
            "Файл '{}' уже существует",
            new_download.filename
        )));
    }
    let new_path = update_file_with_backup_rollback(
        target_dir,
        old_file_name,
        &new_download.filename,
        new_download.sha1.as_ref(),
        new_download.sha512.as_ref(),
        |dest| mq_core::platform::link_or_copy(&cas_blob, dest).map_err(MqError::Io),
    )?;
    let (actual_sha1, actual_sha512, _) = stream_hash_file_sha1_sha512(&new_path)?;
    let dep_meta = record_updated_lock_entry(
        target_dir,
        old_file_name,
        new_download,
        kind,
        source,
        actual_sha1,
        actual_sha512,
        (false, Vec::new()),
    )?;
    if let Some(inst_dir) = resolve_instance_dir_from_target(target_dir, kind) {
        if inst_dir != target_dir {
            record_updated_lock_entry(
                inst_dir,
                old_file_name,
                new_download,
                kind,
                source,
                actual_sha1,
                actual_sha512,
                dep_meta,
            )?;
        }
    }
    Ok(new_path)
}

fn resolve_instance_dir_from_target(target_dir: &Path, kind: ProjectKind) -> Option<&Path> {
    let sub = kind.target_subfolder();
    if sub.is_empty() {
        Some(target_dir)
    } else if target_dir.file_name().and_then(|n| n.to_str()) == Some(sub) {
        target_dir.parent()
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn record_updated_lock_entry(
    lock_dir: &Path,
    old_file_name: &str,
    new_download: &ResolvedModDownload,
    kind: ProjectKind,
    source: LockSource,
    actual_sha1: Sha1Digest,
    actual_sha512: Sha512Digest,
    fallback_dep: (bool, Vec<String>),
) -> MqResult<(bool, Vec<String>)> {
    let mut lock = ModLockFile::load_or_default(lock_dir);
    let existing = lock
        .find_by_filename(old_file_name)
        .map(|(k, e)| (k.clone(), e.installed_as_dependency, e.required_by.clone()));
    let (installed_as_dependency, required_by) = match existing {
        Some((old_key, dep, req_by)) => {
            if old_key != new_download.project_id {
                lock.entries.remove(&old_key);
            }
            (dep, req_by)
        }
        None => fallback_dep,
    };

    lock.record_install(
        new_download.project_id.clone(),
        ModLockEntry {
            source,
            project_id: new_download.project_id.clone(),
            version_id: new_download.version_id.clone(),
            file_id: Some(new_download.version_id.clone()),
            filename: new_download.filename.clone(),
            sha1: Some(actual_sha1.to_hex()),
            sha512: actual_sha512.to_hex(),
            installed_as_dependency,
            required_by: required_by.clone(),
            kind,
        },
    );
    lock.save(lock_dir).map_err(|e| {
        MqError::Internal(format!("Не удалось сохранить сведения об обновлении: {e}"))
    })?;
    Ok((installed_as_dependency, required_by))
}

/// Report summarizing installed and missing mod dependencies.
#[derive(Debug, Clone, Default)]
pub struct AutoFixDepsReport {
    pub installed: Vec<String>,
    pub not_found: Vec<String>,
}

/// Automatically resolves and installs missing mod dependencies for a given Minecraft version and loader.
pub async fn auto_install_missing_dependencies(
    mods_dir: &Path,
    missing_ids: &[String],
    mc_version: &str,
    loader: mq_core::ModLoaderKind,
    cf_api_key: Option<&str>,
) -> MqResult<AutoFixDepsReport> {
    auto_install_missing_dependencies_with_api_base(
        mods_dir,
        missing_ids,
        mc_version,
        loader,
        cf_api_key,
        "https://api.modrinth.com/v2",
    )
    .await
}

async fn auto_install_missing_dependencies_with_api_base(
    mods_dir: &Path,
    missing_ids: &[String],
    mc_version: &str,
    loader: mq_core::ModLoaderKind,
    _cf_api_key: Option<&str>,
    api_base: &str,
) -> MqResult<AutoFixDepsReport> {
    fs::create_dir_all(mods_dir)?;
    let client = reqwest::Client::builder()
        .user_agent("MrQuster/MQ")
        .build()
        .map_err(|e| MqError::Network(e.to_string()))?;

    let mut report = AutoFixDepsReport::default();
    let loader_str = loader.as_str();
    let api_root = api_base.trim_end_matches('/');

    let inst_dir_opt = resolve_instance_dir_from_target(mods_dir, ProjectKind::Mod)
        .filter(|d| *d != mods_dir)
        .map(Path::to_path_buf);

    for id in missing_ids {
        let trimmed_id = id.trim();
        if trimmed_id.is_empty() {
            continue;
        }

        let url = format!(
            "{api_root}/project/{trimmed_id}/version?game_versions=[\"{mc_version}\"]&loaders=[\"{loader_str}\"]"
        );
        let mut installed_ok = false;
        if let Ok(resp) = client.get(&url).send().await {
            if resp.status().is_success() {
                if let Ok(versions) = resp.json::<Vec<serde_json::Value>>().await {
                    if let Some(v) = versions.first() {
                        let version_id = v
                            .get("id")
                            .and_then(|x| x.as_str())
                            .unwrap_or_default()
                            .to_owned();
                        if let Some(files) = v.get("files").and_then(|f| f.as_array()) {
                            let file_entry = files
                                .iter()
                                .find(|f| {
                                    f.get("primary").and_then(|p| p.as_bool()).unwrap_or(false)
                                })
                                .or_else(|| files.first());
                            if let Some(file_obj) = file_entry {
                                if let (Some(dl_url), Some(filename)) = (
                                    file_obj.get("url").and_then(|u| u.as_str()),
                                    file_obj.get("filename").and_then(|f| f.as_str()),
                                ) {
                                    let safe_target = (!filename.contains('/')
                                        && !filename.contains('\\'))
                                    .then(|| resolve_safe_path(mods_dir, filename).ok())
                                    .flatten();

                                    let url_ok = validate_content_download_url(dl_url).is_ok();
                                    let hashes_obj = file_obj.get("hashes");
                                    let expected_sha1 = hashes_obj
                                        .and_then(|h| h.get("sha1"))
                                        .and_then(|s| s.as_str())
                                        .map(Sha1Digest::from_hex);
                                    let expected_sha512 = hashes_obj
                                        .and_then(|h| h.get("sha512"))
                                        .and_then(|s| s.as_str())
                                        .map(Sha512Digest::from_hex);
                                    let hashes_parse_ok =
                                        expected_sha1.as_ref().map(|r| r.is_ok()).unwrap_or(true)
                                            && expected_sha512
                                                .as_ref()
                                                .map(|r| r.is_ok())
                                                .unwrap_or(true);

                                    if let (Some(_target), true, true) =
                                        (safe_target, url_ok, hashes_parse_ok)
                                    {
                                        if let Ok(dl_resp) = client.get(dl_url).send().await {
                                            if dl_resp.status().is_success() {
                                                if let Ok(bytes) = dl_resp.bytes().await {
                                                    let actual_sha1 = {
                                                        let mut h = Sha1::new();
                                                        h.update(&bytes);
                                                        Sha1Digest::from_bytes(h.finalize().into())
                                                    };
                                                    let actual_sha512 = {
                                                        let mut h = Sha512::new();
                                                        h.update(&bytes);
                                                        Sha512Digest::from_bytes(
                                                            h.finalize().into(),
                                                        )
                                                    };

                                                    let sha1_matches = match expected_sha1 {
                                                        Some(Ok(exp)) => exp == actual_sha1,
                                                        Some(Err(_)) => false,
                                                        None => true,
                                                    };
                                                    let sha512_matches = match expected_sha512 {
                                                        Some(Ok(exp)) => exp == actual_sha512,
                                                        Some(Err(_)) => false,
                                                        None => true,
                                                    };

                                                    if sha1_matches && sha512_matches {
                                                        // Network work is complete. Serialize and reload fresh
                                                        // tracking data instead of persisting a pre-HTTP snapshot.
                                                        let mutex = content_commit_mutex(
                                                            content_root(mods_dir),
                                                        );
                                                        let _guard =
                                                            mutex.lock().unwrap_or_else(|poison| {
                                                                poison.into_inner()
                                                            });
                                                        let target =
                                                            resolve_safe_path(mods_dir, filename)?;
                                                        mq_core::platform::atomic_write(
                                                            &target, &bytes,
                                                        )?;
                                                        {
                                                            let mut target_lock =
                                                                ModLockFile::load_or_default(
                                                                    mods_dir,
                                                                );
                                                            let existing =
                                                                target_lock.entries.get(trimmed_id);
                                                            let existing_req_by = existing
                                                                .map(|e| e.required_by.clone())
                                                                .unwrap_or_default();
                                                            let dependency =
                                                                existing.is_none_or(|e| {
                                                                    e.installed_as_dependency
                                                                });
                                                            let entry = ModLockEntry {
                                                                source: LockSource::Modrinth,
                                                                project_id: trimmed_id.to_owned(),
                                                                version_id: version_id.clone(),
                                                                file_id: (!version_id.is_empty())
                                                                    .then_some(version_id),
                                                                filename: filename.to_owned(),
                                                                sha1: Some(actual_sha1.to_hex()),
                                                                sha512: actual_sha512.to_hex(),
                                                                installed_as_dependency: dependency,
                                                                required_by: existing_req_by,
                                                                kind: ProjectKind::Mod,
                                                            };
                                                            target_lock.record_install(
                                                                trimmed_id.to_owned(),
                                                                entry.clone(),
                                                            );
                                                            target_lock.save(mods_dir)
                                                                .map_err(|e| MqError::Internal(format!("Не удалось сохранить сведения о зависимости: {e}")))?;
                                                            if let Some(ref inst_dir) = inst_dir_opt
                                                            {
                                                                let mut il =
                                                                    ModLockFile::load_for_instance(
                                                                        inst_dir,
                                                                    );
                                                                il.record_install(
                                                                    trimmed_id.to_owned(),
                                                                    entry,
                                                                );
                                                                il.save_for_instance(inst_dir)
                                                                    .map_err(|e| MqError::Internal(format!("Не удалось сохранить сведения об инстансе: {e}")))?;
                                                            }
                                                            report
                                                                .installed
                                                                .push(filename.to_string());
                                                            installed_ok = true;
                                                        }
                                                    } else {
                                                        tracing::warn!(
                                                            project_id = %trimmed_id,
                                                            filename = %filename,
                                                            "Dependency hash verification failed"
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if !installed_ok {
            report.not_found.push(trimmed_id.to_string());
        }
    }

    Ok(report)
}

/// Metadata describing an available modpack update.
#[derive(Debug, Clone)]
pub struct ModpackUpdateInfo {
    pub latest_version_id: String,
    pub latest_version_name: String,
    pub changelog: String,
    pub download_url: String,
    pub source: String,
}

/// Checks whether an update is available for an installed modpack.
pub async fn check_modpack_update(
    source: &str,
    project_id: &str,
    current_version_id: &str,
    _cf_api_key: Option<&str>,
) -> MqResult<Option<ModpackUpdateInfo>> {
    let client = reqwest::Client::builder()
        .user_agent("MrQuster/MQ")
        .build()
        .map_err(|e| MqError::Network(e.to_string()))?;

    if source.eq_ignore_ascii_case("modrinth") {
        let url = format!("https://api.modrinth.com/v2/project/{project_id}/version");
        if let Ok(resp) = client.get(&url).send().await {
            if resp.status().is_success() {
                if let Ok(versions) = resp.json::<Vec<serde_json::Value>>().await {
                    if let Some(first) = versions.first() {
                        let vid = first.get("id").and_then(|v| v.as_str()).unwrap_or_default();
                        if !vid.is_empty() && vid != current_version_id {
                            let name = first.get("name").and_then(|v| v.as_str()).unwrap_or(vid);
                            let changelog = first
                                .get("changelog")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let dl_url = first
                                .get("files")
                                .and_then(|f| f.as_array())
                                .and_then(|arr| {
                                    arr.iter()
                                        .find(|f| {
                                            f.get("primary")
                                                .and_then(|p| p.as_bool())
                                                .unwrap_or(false)
                                        })
                                        .or_else(|| arr.first())
                                })
                                .and_then(|f| f.get("url").and_then(|u| u.as_str()))
                                .unwrap_or_default();

                            if !dl_url.is_empty() {
                                return Ok(Some(ModpackUpdateInfo {
                                    latest_version_id: vid.to_string(),
                                    latest_version_name: name.to_string(),
                                    changelog: changelog.to_string(),
                                    download_url: dl_url.to_string(),
                                    source: "modrinth".to_string(),
                                }));
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(None)
}

/// Applies a modpack update archive, preserving saves, options, servers, screenshots, and xaero data.
pub async fn apply_modpack_update(
    instance_dir: &Path,
    info: &ModpackUpdateInfo,
    _cf_api_key: Option<&str>,
) -> MqResult<usize> {
    validate_content_download_url(&info.download_url)?;

    let client = reqwest::Client::builder()
        .user_agent("MrQuster/MQ")
        .build()
        .map_err(|e| MqError::Network(format!("client build error: {e}")))?;

    let resp = client
        .get(&info.download_url)
        .send()
        .await
        .map_err(|e| MqError::Network(format!("download failed: {e}")))?;
    if !resp.status().is_success() {
        return Err(MqError::Network(format!(
            "modpack update HTTP error: {}",
            resp.status()
        )));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| MqError::Network(format!("read bytes failed: {e}")))?;

    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes))
        .map_err(|e| MqError::Archive(format!("corrupt zip archive: {e}")))?;
    let is_mrpack = zip.by_name("modrinth.index.json").is_ok();

    if is_mrpack {
        drop(zip);
        use std::io::Write as _;
        let mut tmp_mrpack = tempfile::NamedTempFile::new()?;
        tmp_mrpack.write_all(&bytes)?;
        tmp_mrpack.flush()?;

        let mut fallback_root = None;
        let paths = match instance_dir
            .parent()
            .filter(|p| p.file_name().and_then(|n| n.to_str()) == Some("instances"))
            .and_then(|p| p.parent())
        {
            Some(data_root) => MqPaths::with_root(data_root),
            None => {
                let tmp = tempfile::tempdir()?;
                let p = MqPaths::with_root(tmp.path());
                fallback_root = Some(tmp);
                p
            }
        };

        let net = NetEngine::with_defaults()?;
        let compute_pool = ComputePool::default();
        let epoch = CancelEpoch::new();
        let guard = epoch.snapshot();

        let outcome = crate::mrpack::update_mrpack(
            tmp_mrpack.path(),
            instance_dir,
            &paths,
            &net,
            &compute_pool,
            &guard,
            None,
        )
        .await?;
        drop(fallback_root);

        return Ok(outcome.install_outcome.installed_files.len()
            + outcome.install_outcome.overrides_extracted
            + outcome.install_outcome.client_overrides_extracted);
    }

    if zip.len() > crate::zip_safe::DEFAULT_MAX_ZIP_ENTRIES {
        return Err(MqError::Archive(format!(
            "zip-bomb detected: archive contains {} entries (limit: {})",
            zip.len(),
            crate::zip_safe::DEFAULT_MAX_ZIP_ENTRIES
        )));
    }

    let mut updated_count = 0;
    let mut total_written = 0u64;
    let max_entry = crate::zip_safe::DEFAULT_MAX_ENTRY_UNCOMPRESSED_BYTES;
    let max_total = crate::zip_safe::DEFAULT_MAX_TOTAL_UNCOMPRESSED_BYTES;
    let preserve_prefixes = ["saves/", "screenshots/", "xaero/"];
    let preserve_exact = ["options.txt", "servers.dat"];

    for i in 0..zip.len() {
        let file = zip
            .by_index(i)
            .map_err(|e| MqError::Archive(format!("zip entry error: {e}")))?;
        if file.is_symlink()
            || file
                .unix_mode()
                .is_some_and(crate::zip_safe::is_unix_symlink_mode)
        {
            continue;
        }
        let raw_name = file
            .name()
            .map_err(|e| MqError::Archive(format!("invalid zip entry name: {e}")))?
            .into_owned();
        let normalized = raw_name.replace('\\', "/");

        let rel_path = if let Some(stripped) = normalized.strip_prefix("overrides/") {
            stripped
        } else if let Some(stripped) = normalized.strip_prefix("client-overrides/") {
            stripped
        } else {
            &normalized
        };

        if rel_path.is_empty() {
            continue;
        }

        let is_preserved = preserve_prefixes
            .iter()
            .any(|prefix| rel_path.starts_with(prefix))
            || preserve_exact.contains(&rel_path);

        if is_preserved {
            continue;
        }

        let out_path = mq_core::resolve_safe_path(instance_dir, rel_path)?;
        if file.is_dir() || rel_path.ends_with('/') {
            fs::create_dir_all(&out_path)?;
        } else {
            if let Some(p) = out_path.parent() {
                fs::create_dir_all(p)?;
            }
            let mut limited = file.take(max_entry + 1);
            let mut out = fs::File::create(&out_path)?;
            let copied = std::io::copy(&mut limited, &mut out)?;
            total_written = total_written.saturating_add(copied);
            if copied > max_entry || total_written > max_total {
                drop(out);
                let _ = remove_file_with_retry(&out_path);
                return Err(MqError::Archive(format!(
                    "zip-bomb detected while extracting '{raw_name}': size limit exceeded"
                )));
            }
            updated_count += 1;
        }
    }

    Ok(updated_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha1::Sha1;
    use tempfile::tempdir;

    #[test]
    fn toggles_and_deletes_mods_cleanly() {
        let dir = tempdir().unwrap();
        let jar = dir.path().join("testmod.jar");
        fs::write(&jar, b"content").unwrap();

        // 1. Disable
        let disabled = toggle_mod(dir.path(), "testmod.jar").unwrap();
        assert_eq!(disabled.file_name().unwrap(), "testmod.jar.disabled");
        assert!(disabled.exists());
        assert!(!jar.exists());

        // 2. Enable
        let enabled = toggle_mod(dir.path(), "testmod.jar.disabled").unwrap();
        assert_eq!(enabled.file_name().unwrap(), "testmod.jar");
        assert!(enabled.exists());

        // 3. Delete
        delete_mod(dir.path(), "testmod.jar").unwrap();
        assert!(!enabled.exists());
    }

    #[test]
    fn content_target_dir_and_allowed_hosts() {
        let inst = Path::new("/tmp/inst");
        assert_eq!(
            content_target_dir(inst, ProjectKind::Mod),
            PathBuf::from("/tmp/inst/mods")
        );
        assert_eq!(
            content_target_dir(inst, ProjectKind::ResourcePack),
            PathBuf::from("/tmp/inst/resourcepacks")
        );
        assert_eq!(
            content_target_dir(inst, ProjectKind::Shader),
            PathBuf::from("/tmp/inst/shaderpacks")
        );

        assert!(validate_content_download_url(
            "https://cdn.modrinth.com/data/AANobbMI/versions/1/sodium.jar"
        )
        .is_ok());
        assert!(validate_content_download_url(
            "https://edge.forgecdn.net/files/4572/915/sodium.jar"
        )
        .is_ok());
        assert!(validate_content_download_url("").is_err());
        assert!(validate_content_download_url("http://cdn.modrinth.com/sodium.jar").is_err());
        assert!(validate_content_download_url("https://evil.example.com/sodium.jar").is_err());
    }

    #[test]
    fn update_file_with_backup_rolls_back_on_bad_hash_and_cleans_bak_on_success() {
        let dir = tempdir().unwrap();
        let old_file = dir.path().join("sodium-0.5.0.jar");
        fs::write(&old_file, b"old-working-bytes").unwrap();

        let new_bytes = b"new-updated-bytes";
        let mut h = Sha1::new();
        h.update(new_bytes);
        let good_sha1 = Sha1Digest::from_bytes(h.finalize().into());
        let wrong_sha1 = Sha1Digest::from_bytes([0xAB; 20]);

        // 1. Failed update (hash mismatch) must restore old_file from .bak and delete broken new file.
        let err = update_file_with_backup_rollback(
            dir.path(),
            "sodium-0.5.0.jar",
            "sodium-0.6.0.jar",
            Some(&wrong_sha1),
            None,
            |new_path| {
                fs::write(new_path, new_bytes)?;
                Ok(())
            },
        )
        .expect_err("hash mismatch must fail and rollback");
        assert!(err.to_string().contains("SHA-1"));
        assert!(
            old_file.exists(),
            "old file must be restored after rollback"
        );
        assert_eq!(fs::read(&old_file).unwrap(), b"old-working-bytes");
        assert!(!dir.path().join("sodium-0.6.0.jar").exists());
        assert!(!dir.path().join("sodium-0.5.0.jar.bak").exists());

        // 2. Successful update must replace old_file with new_file and remove .bak.
        let updated_path = update_file_with_backup_rollback(
            dir.path(),
            "sodium-0.5.0.jar",
            "sodium-0.6.0.jar",
            Some(&good_sha1),
            None,
            |new_path| {
                fs::write(new_path, new_bytes)?;
                Ok(())
            },
        )
        .expect("valid update succeeds");
        assert_eq!(updated_path, dir.path().join("sodium-0.6.0.jar"));
        assert!(updated_path.exists());
        assert_eq!(fs::read(&updated_path).unwrap(), new_bytes);
        assert!(!old_file.exists());
        assert!(!dir.path().join("sodium-0.5.0.jar.bak").exists());
    }

    #[test]
    fn delete_mod_updates_lockfile_and_reports_orphans() {
        let dir = tempdir().unwrap();
        let mods_dir = dir.path().join("mods");
        fs::create_dir_all(&mods_dir).unwrap();
        fs::write(mods_dir.join("iris.jar"), b"iris").unwrap();
        fs::write(mods_dir.join("sodium.jar"), b"sodium").unwrap();

        let mut lock = ModLockFile::default();
        lock.record_install(
            "iris",
            ModLockEntry::new(LockSource::Modrinth, "iris", "v1", "iris.jar"),
        );
        let mut dep_entry = ModLockEntry::new(LockSource::Modrinth, "sodium", "v2", "sodium.jar");
        dep_entry.installed_as_dependency = true;
        dep_entry.required_by = vec!["iris".into()];
        lock.record_install("sodium", dep_entry);
        lock.save_for_instance(dir.path()).unwrap();

        let orphans = delete_mod_and_find_orphans(dir.path(), "iris.jar").unwrap();
        assert!(!mods_dir.join("iris.jar").exists());
        assert_eq!(orphans, vec!["sodium.jar".to_string()]);

        let updated_lock = ModLockFile::load_for_instance(dir.path());
        assert!(!updated_lock.entries.contains_key("iris"));
        assert!(updated_lock.entries.contains_key("sodium"));
    }

    #[tokio::test]
    async fn install_resolved_content_records_required_by_and_handles_faults() {
        use mq_net::NetConfig;
        use mq_sched::{BufferPool, CancelEpoch, MIN_CHUNK_SIZE};
        use sha2::{Digest as _, Sha512};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let root_bytes = b"root-jar-payload".to_vec();
        let dep_bytes = b"dep-jar-payload".to_vec();
        let sha1_of = |b: &[u8]| {
            let mut h = Sha1::new();
            h.update(b);
            Sha1Digest::from_bytes(h.finalize().into())
        };
        let sha512_of = |b: &[u8]| {
            let mut h = Sha512::new();
            h.update(b);
            Sha512Digest::from_bytes(h.finalize().into())
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let root_b = root_bytes.clone();
        let dep_b = dep_bytes.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let root_b = root_b.clone();
                let dep_b = dep_b.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 1024];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    match path {
                        "/ok-root.jar" => {
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                root_b.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(&root_b).await;
                        }
                        "/ok-dep.jar" => {
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                dep_b.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(&dep_b).await;
                        }
                        "/bad-hash.jar" => {
                            let bad = b"corrupted-bytes";
                            let hdr = format!(
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                bad.len()
                            );
                            let _ = stream.write_all(hdr.as_bytes()).await;
                            let _ = stream.write_all(bad).await;
                        }
                        _ => {
                            let _ = stream
                                .write_all(
                                    b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                )
                                .await;
                        }
                    }
                });
            }
        });

        let tmp = tempdir().unwrap();
        let paths = MqPaths::with_root(tmp.path().join("data"));
        let inst_dir = paths.instance_dir("fabric-test");
        let epoch = Arc::new(CancelEpoch::new());
        let buffer_pool = Arc::new(BufferPool::with_limits(MIN_CHUNK_SIZE, 4, 4));
        let net = NetEngine::with_components(
            NetConfig::default().with_max_retries(0),
            buffer_pool,
            epoch.clone(),
            None,
        )
        .unwrap();

        // 1. Batch install of root + dependency records `required_by`
        let downloads = vec![
            ResolvedModDownload {
                project_id: "root-mod".into(),
                version_id: "v1".into(),
                filename: "root-mod.jar".into(),
                url: format!("http://{addr}/ok-root.jar"),
                size: root_bytes.len() as u64,
                sha1: Some(sha1_of(&root_bytes)),
                sha512: Some(sha512_of(&root_bytes)),
                is_dependency: false,
            },
            ResolvedModDownload {
                project_id: "dep-lib".into(),
                version_id: "v2".into(),
                filename: "dep-lib.jar".into(),
                url: format!("http://{addr}/ok-dep.jar"),
                size: dep_bytes.len() as u64,
                sha1: Some(sha1_of(&dep_bytes)),
                sha512: Some(sha512_of(&dep_bytes)),
                is_dependency: true,
            },
        ];
        let guard = epoch.snapshot();
        install_resolved_content(
            &downloads,
            &inst_dir,
            ProjectKind::Mod,
            LockSource::Modrinth,
            &paths,
            &net,
            &guard,
        )
        .await
        .expect("batch install succeeds");

        let lock = ModLockFile::load_for_instance(&inst_dir);
        let dep_entry = lock.entries.get("dep-lib").expect("dep-lib in lockfile");
        assert!(dep_entry.installed_as_dependency);
        assert_eq!(dep_entry.required_by, vec!["root-mod".to_string()]);

        // 2. Network error (500)
        let err_dl = vec![ResolvedModDownload {
            project_id: "err-mod".into(),
            version_id: "v1".into(),
            filename: "err-mod.jar".into(),
            url: format!("http://{addr}/err-500.jar"),
            size: 10,
            sha1: None,
            sha512: None,
            is_dependency: false,
        }];
        assert!(install_resolved_content(
            &err_dl,
            &inst_dir,
            ProjectKind::Mod,
            LockSource::Modrinth,
            &paths,
            &net,
            &guard,
        )
        .await
        .is_err());
        assert!(!inst_dir.join("mods").join("err-mod.jar").exists());

        // 3. Corrupt hash
        let bad_hash_dl = vec![ResolvedModDownload {
            project_id: "bad-hash".into(),
            version_id: "v1".into(),
            filename: "bad-hash.jar".into(),
            url: format!("http://{addr}/bad-hash.jar"),
            size: 15,
            sha1: Some(sha1_of(&root_bytes)),
            sha512: None,
            is_dependency: false,
        }];
        assert!(install_resolved_content(
            &bad_hash_dl,
            &inst_dir,
            ProjectKind::Mod,
            LockSource::Modrinth,
            &paths,
            &net,
            &guard,
        )
        .await
        .is_err());
        assert!(!inst_dir.join("mods").join("bad-hash.jar").exists());

        // 4. Cancellation via CancelEpoch
        epoch.cancel_and_advance();
        let ok_again = vec![ResolvedModDownload {
            project_id: "cancelled-mod".into(),
            version_id: "v1".into(),
            filename: "cancelled-mod.jar".into(),
            url: format!("http://{addr}/ok-root.jar"),
            size: root_bytes.len() as u64,
            sha1: Some(sha1_of(&root_bytes)),
            sha512: Some(sha512_of(&root_bytes)),
            is_dependency: false,
        }];
        assert!(install_resolved_content(
            &ok_again,
            &inst_dir,
            ProjectKind::Mod,
            LockSource::Modrinth,
            &paths,
            &net,
            &guard,
        )
        .await
        .is_err());
        assert!(!inst_dir.join("mods").join("cancelled-mod.jar").exists());
    }

    #[test]
    fn toggle_and_delete_mod_handle_readonly_uppercase_and_existing_dest() {
        let dir = tempdir().unwrap();

        // 1. Existing read-only destination + read-only source with uppercase `.JAR`
        let src = dir.path().join("OptiMod.JAR");
        let existing_dst = dir.path().join("OptiMod.JAR.disabled");
        fs::write(&src, b"new-jar").unwrap();
        fs::write(&existing_dst, b"stale-disabled").unwrap();

        let mut ro = fs::metadata(&existing_dst).unwrap().permissions();
        ro.set_readonly(true);
        fs::set_permissions(&existing_dst, ro).unwrap();

        let disabled = toggle_mod(dir.path(), "OptiMod.JAR").expect("toggle uppercase JAR");
        assert_eq!(disabled, existing_dst);
        assert_eq!(fs::read(&disabled).unwrap(), b"new-jar");

        // Re-enable uppercase `.JAR.disabled`
        let enabled = toggle_mod(dir.path(), "OptiMod.JAR.disabled").expect("re-enable");
        assert_eq!(enabled, src);

        // Delete read-only mod cleanly
        let mut ro_src = fs::metadata(&enabled).unwrap().permissions();
        ro_src.set_readonly(true);
        fs::set_permissions(&enabled, ro_src).unwrap();
        delete_mod(dir.path(), "OptiMod.JAR").expect("delete read-only mod");
        assert!(!enabled.exists());
    }

    #[test]
    fn auto_fix_deps_report_default_and_roundtrip() {
        let mut report = AutoFixDepsReport::default();
        report.installed.push("fabric-api.jar".into());
        report.not_found.push("unknown-dep".into());
        assert_eq!(report.installed.len(), 1);
        assert_eq!(report.not_found.len(), 1);
    }

    #[tokio::test]
    async fn autofix_does_not_overwrite_content_committed_during_http() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (requested_tx, requested_rx) = tokio::sync::oneshot::channel();
        let (resume_tx, resume_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            let (mut metadata, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let _ = metadata.read(&mut request).await;
            requested_tx.send(()).unwrap();
            resume_rx.await.unwrap();
            let bytes = b"autofix-fixture";
            let response = serde_json::json!([{"id":"dep-v1","files":[{"primary":true,
                "url":format!("http://{addr}/dep.jar"),"filename":"dep.jar"}]}])
            .to_string();
            let header=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",response.len());
            metadata.write_all(header.as_bytes()).await.unwrap();
            metadata.write_all(response.as_bytes()).await.unwrap();
            drop(metadata);
            let (mut file, _) = listener.accept().await.unwrap();
            let _ = file.read(&mut request).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            file.write_all(header.as_bytes()).await.unwrap();
            file.write_all(bytes).await.unwrap();
        });
        let tmp = tempdir().unwrap();
        let instance = tmp.path().join("instance");
        let mods = instance.join("mods");
        fs::create_dir_all(&mods).unwrap();
        let ids = vec!["dep-id".to_owned()];
        let api = format!("http://{addr}");
        let mut future = Box::pin(auto_install_missing_dependencies_with_api_base(
            &mods,
            &ids,
            "1.21.4",
            mq_core::ModLoaderKind::Fabric,
            None,
            &api,
        ));
        tokio::select! {
            received=tokio::time::timeout(std::time::Duration::from_secs(5),requested_rx)=>{received.unwrap().unwrap();},
            result=&mut future=>panic!("autofix completed before mock response: {result:?}"),
        }
        // Reproduce another catalog commit occurring after autofix started its HTTP request.
        {
            let mutex = content_commit_mutex(&instance);
            let _guard = mutex.lock().unwrap();
            let mut lock = ModLockFile::load_for_instance(&instance);
            lock.record_install(
                "catalog-new",
                ModLockEntry::new(
                    LockSource::CurseForge,
                    "catalog-new",
                    "latest",
                    "catalog.jar",
                ),
            );
            lock.save_for_instance(&instance).unwrap();
        }
        resume_tx.send(()).unwrap();
        assert_eq!(future.await.unwrap().installed, vec!["dep.jar"]);
        for path in [&instance, &mods] {
            let lock = ModLockFile::load_or_default(path);
            assert!(lock.entries.contains_key("catalog-new"));
            assert!(lock.entries.contains_key("dep-id"));
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn auto_install_deps_validates_path_url_hashes_and_updates_lockfile() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let good_bytes = b"good-dep-jar-bytes".to_vec();
        let good_sha1 = {
            let mut h = Sha1::new();
            h.update(&good_bytes);
            Sha1Digest::from_bytes(h.finalize().into()).to_hex()
        };
        let good_sha512 = {
            let mut h = Sha512::new();
            h.update(&good_bytes);
            Sha512Digest::from_bytes(h.finalize().into()).to_hex()
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let good_b = good_bytes.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let good_b = good_b.clone();
                let s1 = good_sha1.clone();
                let s512 = good_sha512.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let (status, body): (&str, Vec<u8>) =
                        if path.starts_with("/project/good-dep/version") {
                            let json = serde_json::json!([{
                                "id": "ver-good",
                                "files": [{
                                    "primary": true,
                                    "url": format!("http://{addr}/files/good-dep.jar"),
                                    "filename": "good-dep.jar",
                                    "hashes": { "sha1": s1, "sha512": s512 }
                                }]
                            }]);
                            ("200 OK", json.to_string().into_bytes())
                        } else if path.starts_with("/project/bad-path/version") {
                            let json = serde_json::json!([{
                                "id": "ver-badpath",
                                "files": [{
                                    "primary": true,
                                    "url": format!("http://{addr}/files/good-dep.jar"),
                                    "filename": "../../escape.jar"
                                }]
                            }]);
                            ("200 OK", json.to_string().into_bytes())
                        } else if path.starts_with("/project/bad-hash/version") {
                            let json = serde_json::json!([{
                                "id": "ver-badhash",
                                "files": [{
                                    "primary": true,
                                    "url": format!("http://{addr}/files/good-dep.jar"),
                                    "filename": "tampered.jar",
                                    "hashes": { "sha1": "0000000000000000000000000000000000000000" }
                                }]
                            }]);
                            ("200 OK", json.to_string().into_bytes())
                        } else if path.starts_with("/project/bad-url/version") {
                            let json = serde_json::json!([{
                                "id": "ver-badurl",
                                "files": [{
                                    "primary": true,
                                    "url": "https://evil.example.com/bad.jar",
                                    "filename": "badurl.jar"
                                }]
                            }]);
                            ("200 OK", json.to_string().into_bytes())
                        } else if path == "/files/good-dep.jar" {
                            ("200 OK", good_b)
                        } else {
                            ("404 Not Found", b"{}".to_vec())
                        };
                    let hdr = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                });
            }
        });

        let tmp = tempdir().unwrap();
        let inst_dir = tmp.path().join("inst");
        let mods_dir = inst_dir.join("mods");
        let missing = vec![
            "good-dep".to_owned(),
            "bad-path".to_owned(),
            "bad-hash".to_owned(),
            "bad-url".to_owned(),
        ];
        let report = auto_install_missing_dependencies_with_api_base(
            &mods_dir,
            &missing,
            "1.21.1",
            mq_core::ModLoaderKind::Fabric,
            None,
            &format!("http://{addr}"),
        )
        .await
        .unwrap();

        assert_eq!(report.installed, vec!["good-dep.jar"]);
        assert_eq!(report.not_found, vec!["bad-path", "bad-hash", "bad-url"]);
        assert!(mods_dir.join("good-dep.jar").is_file());
        assert!(!tmp.path().join("escape.jar").exists());
        assert!(!mods_dir.join("tampered.jar").exists());
        assert!(!mods_dir.join("badurl.jar").exists());

        let mods_lock = ModLockFile::load_or_default(&mods_dir);
        let inst_lock = ModLockFile::load_or_default(&inst_dir);
        assert!(mods_lock.entries.contains_key("good-dep"));
        assert!(inst_lock.entries.contains_key("good-dep"));
        assert!(mods_lock.entries["good-dep"].installed_as_dependency);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_content_jobs_preserve_all_tracking_entries() {
        use mq_net::NetConfig;
        use mq_sched::{BufferPool, MIN_CHUNK_SIZE};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut request = [0; 1024];
                    let _ = socket.read(&mut request).await;
                    let body = b"fixture-content";
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = socket.write_all(header.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                });
            }
        });
        let tmp = tempdir().unwrap();
        let paths = MqPaths::with_root(tmp.path().join("data"));
        let inst_dir = paths.instance_dir("concurrent-test");
        let epoch = Arc::new(CancelEpoch::new());
        let net = Arc::new(
            NetEngine::with_components(
                NetConfig::default().with_max_retries(0),
                Arc::new(BufferPool::with_limits(MIN_CHUNK_SIZE, 8, 8)),
                epoch.clone(),
                None,
            )
            .unwrap(),
        );
        let mut tasks = Vec::new();
        for i in 0..12 {
            let paths = paths.clone();
            let dir = inst_dir.clone();
            let net = net.clone();
            let guard = epoch.snapshot();
            let kind = if i % 3 == 0 {
                ProjectKind::ResourcePack
            } else {
                ProjectKind::Mod
            };
            let source = if i % 2 == 0 {
                LockSource::Modrinth
            } else {
                LockSource::CurseForge
            };
            tasks.push(tokio::spawn(async move {
                let dl = ResolvedModDownload {
                    project_id: format!("p-{i}"),
                    version_id: "v1".into(),
                    filename: format!("p-{i}.jar"),
                    url: format!("http://{addr}/p-{i}.jar"),
                    size: 15,
                    sha1: None,
                    sha512: None,
                    is_dependency: false,
                };
                install_resolved_content(&[dl], &dir, kind, source, &paths, &net, &guard).await
            }));
        }
        for task in tasks {
            task.await.unwrap().unwrap();
        }
        let root = ModLockFile::load_or_default(&inst_dir);
        assert_eq!(root.entries.len(), 12);
        for i in 0..12 {
            assert!(root.entries.contains_key(&format!("p-{i}")));
            let sub = if i % 3 == 0 { "resourcepacks" } else { "mods" };
            assert_eq!(
                fs::read(inst_dir.join(sub).join(format!("p-{i}.jar"))).unwrap(),
                b"fixture-content"
            );
        }
        server.abort();
    }

    #[tokio::test]
    async fn dropping_update_future_during_network_retains_live_original() {
        use mq_net::NetConfig;
        use mq_sched::{BufferPool, MIN_CHUNK_SIZE};
        use std::sync::Arc;
        use tokio::io::AsyncReadExt;
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (connected_tx, connected_rx) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0; 1024];
                let _ = socket.read(&mut request).await;
                let _ = connected_tx.send(());
                std::future::pending::<()>().await;
            }
        });
        let tmp = tempdir().unwrap();
        let paths = MqPaths::with_root(tmp.path().join("data"));
        let target = paths.instance_dir("cancel-update").join("mods");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("old.jar"), b"old").unwrap();
        let epoch = Arc::new(CancelEpoch::new());
        let net = NetEngine::with_components(
            NetConfig::default().with_max_retries(0),
            Arc::new(BufferPool::with_limits(MIN_CHUNK_SIZE, 4, 4)),
            epoch.clone(),
            None,
        )
        .unwrap();
        let guard = epoch.snapshot();
        let dl = ResolvedModDownload {
            project_id: "p".into(),
            version_id: "v2".into(),
            filename: "new.jar".into(),
            url: format!("http://{addr}/new.jar"),
            size: 5,
            sha1: None,
            sha512: None,
            is_dependency: false,
        };
        let mut future = Box::pin(update_installed_content(
            &target,
            "old.jar",
            &dl,
            ProjectKind::Mod,
            LockSource::Modrinth,
            &paths,
            &net,
            &guard,
        ));
        tokio::select! {
            connected=tokio::time::timeout(std::time::Duration::from_secs(5),connected_rx)=>{connected.unwrap().unwrap();},
            result=&mut future=>panic!("update completed before slow server: {result:?}"),
        }
        drop(future);
        assert_eq!(fs::read(target.join("old.jar")).unwrap(), b"old");
        assert!(!target.join("old.jar.bak").exists());
        assert!(!target.join("new.jar").exists());
        server.abort();
    }

    #[tokio::test]
    async fn update_installed_content_and_delete_sync_instance_and_target_lockfiles() {
        use mq_net::NetConfig;
        use mq_sched::{BufferPool, CancelEpoch, MIN_CHUNK_SIZE};
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let new_bytes = b"sodium-0.6.0-payload".to_vec();
        let new_sha1 = {
            let mut h = Sha1::new();
            h.update(&new_bytes);
            Sha1Digest::from_bytes(h.finalize().into())
        };
        let new_sha512 = {
            let mut h = Sha512::new();
            h.update(&new_bytes);
            Sha512Digest::from_bytes(h.finalize().into())
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let body = new_bytes.clone();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf).await;
                let hdr = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(hdr.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });

        let tmp = tempdir().unwrap();
        let paths = MqPaths::with_root(tmp.path().join("data"));
        let inst_dir = paths.instance_dir("sync-test");
        let mods_dir = inst_dir.join("mods");
        fs::create_dir_all(&mods_dir).unwrap();
        fs::write(mods_dir.join("sodium-0.5.0.jar"), b"old").unwrap();

        let mut init_lock = ModLockFile::default();
        init_lock.record_install(
            "AANobbMI",
            ModLockEntry::new(LockSource::Modrinth, "AANobbMI", "v05", "sodium-0.5.0.jar"),
        );
        init_lock.save_for_instance(&inst_dir).unwrap();

        let epoch = Arc::new(CancelEpoch::new());
        let net = NetEngine::with_components(
            NetConfig::default().with_max_retries(0),
            Arc::new(BufferPool::with_limits(MIN_CHUNK_SIZE, 4, 4)),
            epoch.clone(),
            None,
        )
        .unwrap();
        let guard = epoch.snapshot();

        let dl = ResolvedModDownload {
            project_id: "AANobbMI".into(),
            version_id: "v06".into(),
            filename: "sodium-0.6.0.jar".into(),
            url: format!("http://{addr}/sodium-0.6.0.jar"),
            size: new_bytes.len() as u64,
            sha1: Some(new_sha1),
            sha512: Some(new_sha512),
            is_dependency: false,
        };

        update_installed_content(
            &mods_dir,
            "sodium-0.5.0.jar",
            &dl,
            ProjectKind::Mod,
            LockSource::Modrinth,
            &paths,
            &net,
            &guard,
        )
        .await
        .unwrap();

        let root_lock: ModLockFile =
            serde_json::from_str(&fs::read_to_string(inst_dir.join(".mq-lock.json")).unwrap())
                .unwrap();
        let target_lock: ModLockFile =
            serde_json::from_str(&fs::read_to_string(mods_dir.join(".mq-lock.json")).unwrap())
                .unwrap();
        assert_eq!(root_lock.entries["AANobbMI"].filename, "sodium-0.6.0.jar");
        assert_eq!(target_lock.entries["AANobbMI"].filename, "sodium-0.6.0.jar");
        assert_eq!(root_lock.entries["AANobbMI"].version_id, "v06");

        delete_mod_and_find_orphans(&inst_dir, "sodium-0.6.0.jar").unwrap();
        let root_after: ModLockFile =
            serde_json::from_str(&fs::read_to_string(inst_dir.join(".mq-lock.json")).unwrap())
                .unwrap();
        let target_after: ModLockFile =
            serde_json::from_str(&fs::read_to_string(mods_dir.join(".mq-lock.json")).unwrap())
                .unwrap();
        assert!(!root_after.entries.contains_key("AANobbMI"));
        assert!(!target_after.entries.contains_key("AANobbMI"));
    }

    #[tokio::test]
    async fn apply_modpack_update_delegates_mrpack_and_skips_symlinks_in_zip() {
        use std::io::Write as _;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        use zip::write::SimpleFileOptions;

        // Build a .mrpack archive with modrinth.index.json and an override
        let mrpack_bytes = {
            let mut cur = std::io::Cursor::new(Vec::new());
            {
                let mut zw = zip::ZipWriter::new(&mut cur);
                let opts = SimpleFileOptions::default();
                let idx = serde_json::json!({
                    "formatVersion": 1,
                    "game": "minecraft",
                    "versionId": "2.0.0",
                    "name": "TestPack",
                    "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.9" },
                    "files": []
                });
                zw.start_file("modrinth.index.json", opts).unwrap();
                zw.write_all(idx.to_string().as_bytes()).unwrap();
                zw.start_file("overrides/config/pack.toml", opts).unwrap();
                zw.write_all(b"updated = true\n").unwrap();
                zw.finish().unwrap();
            }
            cur.into_inner()
        };

        // Build a regular zip containing a symlink + zip-slip test or safe file + preserved options.txt
        let zip_bytes = {
            let mut cur = std::io::Cursor::new(Vec::new());
            {
                let mut zw = zip::ZipWriter::new(&mut cur);
                let opts = SimpleFileOptions::default();
                zw.add_symlink("overrides/evil_link", "/etc/passwd", opts)
                    .unwrap();
                zw.start_file("overrides/options.txt", opts).unwrap();
                zw.write_all(b"overwritten").unwrap();
                zw.start_file("overrides/config/zip.toml", opts).unwrap();
                zw.write_all(b"zip = true\n").unwrap();
                zw.finish().unwrap();
            }
            cur.into_inner()
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mr_b = mrpack_bytes.clone();
        let zp_b = zip_bytes.clone();
        tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut stream, _)) = listener.accept().await {
                    let mr_b = mr_b.clone();
                    let zp_b = zp_b.clone();
                    tokio::spawn(async move {
                        let mut buf = [0u8; 512];
                        let n = stream.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let body = if path == "/pack.mrpack" { mr_b } else { zp_b };
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes()).await;
                        let _ = stream.write_all(&body).await;
                    });
                }
            }
        });

        let tmp = tempdir().unwrap();
        let inst_mr = tmp.path().join("data").join("instances").join("mr-pack");
        fs::create_dir_all(&inst_mr).unwrap();
        let count_mr = apply_modpack_update(
            &inst_mr,
            &ModpackUpdateInfo {
                latest_version_id: "2.0.0".into(),
                latest_version_name: "2.0.0".into(),
                changelog: String::new(),
                download_url: format!("http://{addr}/pack.mrpack"),
                source: "modrinth".into(),
            },
            None,
        )
        .await
        .unwrap();
        assert_eq!(count_mr, 1);
        assert_eq!(
            fs::read_to_string(inst_mr.join("config/pack.toml")).unwrap(),
            "updated = true\n"
        );
        assert!(inst_mr.join(".mq-mrpack-state.json").is_file());

        let inst_zip = tmp.path().join("data").join("instances").join("zip-pack");
        fs::create_dir_all(&inst_zip).unwrap();
        fs::write(inst_zip.join("options.txt"), b"user-options").unwrap();
        let count_zip = apply_modpack_update(
            &inst_zip,
            &ModpackUpdateInfo {
                latest_version_id: "1.1".into(),
                latest_version_name: "1.1".into(),
                changelog: String::new(),
                download_url: format!("http://{addr}/pack.zip"),
                source: "curseforge".into(),
            },
            None,
        )
        .await
        .unwrap();
        assert_eq!(count_zip, 1);
        assert!(!inst_zip.join("evil_link").exists());
        assert_eq!(
            fs::read_to_string(inst_zip.join("options.txt")).unwrap(),
            "user-options"
        );
        assert_eq!(
            fs::read_to_string(inst_zip.join("config/zip.toml")).unwrap(),
            "zip = true\n"
        );
    }
}
