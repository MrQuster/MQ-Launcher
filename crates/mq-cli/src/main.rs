#![deny(clippy::await_holding_lock)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! `mq` — Command Line Interface and Desktop GUI entrypoint.
//!
//! Provides subcommands for:
//! - `mq` (default without args): launch desktop GUI (Wayland/X11/Win32, DX12/Vulkan/OpenGL fallback).
//! - `mq install <version>`: multi-threaded DAG installation into CAS and instance.
//! - `mq verify <instance>`: parallel SHA-1 / SHA-512 integrity check across all cores.
//! - `mq launch <instance>`: launch Minecraft (offline / Ely.by skins / Microsoft) or `--dry-run`.
//! - `mq plan <instance>`: DAG critical path analysis and stage breakdown.
//! - `mq auth`: manage offline, Ely.by, and Microsoft accounts.
//! - `mq mods`: local jar scanner, conflict detector, catalog search and dependency installer.
//! - `mq modpack install`: `.mrpack` and CurseForge `.zip` installer.
//! - `mq bench`: Amdahl law scaling verification and per-core CPU saturation benchmark.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use mq_auth::{
    create_offline_account, resolve_ms_client_id, AccountKind, AccountStore, ElyByClient, MsaClient,
};
use mq_core::{
    AppConfig, CoreCpuLoad, CpuSnapshot, Event, EventBus, GameLogEntry, GameLogLevel, GuiBackend,
    InstallJournal, InstanceId, ModLoaderKind, MqPaths, Sha1Digest, Sha512Digest, ThemePreset,
};
use mq_install::{
    build_game_install_dag_plan, collect_instance_verify_targets, install_game,
    verify_files_parallel, CasStore, InstallRequest,
};
use mq_instances::{InstanceManager, InstanceManifest};
use mq_launch::{
    build_launch_command, discover_java_runtimes_with_extra, ensure_prelaunch_assets,
    required_java_major_for_mc, select_java_runtime, spawn_and_stream_game,
    sync_minecraft_options_lang, LaunchContext,
};
use mq_mods::{
    delete_mod, install_curseforge_modpack, install_mrpack, resolve_dependency_plan,
    resolve_mod_with_dependencies, scan_mods_directory, toggle_mod, CatalogHit, CatalogSource,
    CatalogSourceFilter, ContentProvider, CurseForgeClient, DependencyResolutionPlan,
    InstalledModEntry, LockSource, ModConflict, ModrinthClient, ProjectKind, ProjectVersion,
    ResolveOptions, ResolvedModDownload, SearchQuery,
};
use mq_net::{NetConfig, NetEngine};
use mq_sched::{
    compute_speedup, estimate_serial_fraction, read_peak_rss_mib, thread_ladder, BufferPool,
    CancelEpoch, ComputePool, CpuSampler,
};
use mq_ui::{run_gui_with_factory, UiState};
use testsupport::{MockConfig, MockServer};

pub mod doctor;
use doctor::{cmd_doctor_install, DoctorArgs};

#[derive(Parser)]
#[command(
    name = "mq",
    author = "MrQuster <https://github.com/MrQuster>",
    version,
    about = "High-performance modular Minecraft launcher in Rust/egui by MrQuster",
    long_about = "MQ — high-performance, multithreaded Minecraft launcher for Linux and Windows.\n\
                  Created by MrQuster (https://github.com/MrQuster).\n\
                  Supports Offline mode, Ely.by browser OAuth2 with authlib-injector, Modrinth, and CurseForge.\n\
                  Run 'mq' without arguments to start the GUI, or use subcommands for CLI operations.",
    subcommand_precedence_over_arg = true
)]
struct Cli {
    /// Graphical rendering backend for the UI.
    #[arg(long, value_enum, default_value = "auto", global = true)]
    backend: BackendChoice,

    /// Number of worker threads for Rayon CPU pool (defaults to logical core count).
    #[arg(short = 't', long, global = true)]
    threads: Option<usize>,

    /// Internal restart flag after a self-update.
    #[arg(long)]
    after_update: bool,

    /// Path to a local .mrpack modpack file to open in the import dialog.
    #[arg(value_name = "MRPACK_FILE")]
    open_pack: Option<PathBuf>,

    #[cfg(feature = "test-hooks")]
    /// Run with QA test-hooks sandbox enforcement (requires isolated MQ_DATA_DIR).
    #[arg(long)]
    test_hooks: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[cfg(feature = "test-hooks")]
fn enforce_test_hooks_sandbox(cli: &Cli) -> Result<()> {
    let active = cli.test_hooks || std::env::var_os("MQ_TEST_SANDBOX").is_some();
    if !active {
        return Ok(());
    }
    let data_dir = std::env::var_os("MQ_DATA_DIR")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .context(
            "MQ_DATA_DIR must be set to an isolated sandbox directory when test-hooks is active",
        )?;
    let abs_data =
        strip_windows_verbatim_prefix(std::fs::canonicalize(&data_dir).unwrap_or(data_dir));
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        let forbidden_data = home.join(".local/share/mq");
        let forbidden_cfg = home.join(".config/mq");
        if abs_data.starts_with(&forbidden_data) || abs_data.starts_with(&forbidden_cfg) {
            anyhow::bail!(
                "Refusing to run test-hooks against user profile path: {}",
                abs_data.display()
            );
        }
    }
    #[cfg(target_os = "windows")]
    {
        let abs_lower = abs_data.to_string_lossy().to_ascii_lowercase();
        for env_key in ["LOCALAPPDATA", "APPDATA"] {
            if let Some(base) = std::env::var_os(env_key).map(PathBuf::from) {
                let forbidden = base.join("MQ").to_string_lossy().to_ascii_lowercase();
                if abs_lower == forbidden
                    || abs_lower.starts_with(&format!("{forbidden}\\"))
                    || abs_lower.starts_with(&format!("{forbidden}/"))
                {
                    anyhow::bail!(
                        "Refusing to run test-hooks against user profile path: {}",
                        abs_data.display()
                    );
                }
            }
        }
    }
    Ok(())
}

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum, Debug)]
enum BackendChoice {
    Auto,
    Vulkan,
    Glow,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Launch the game or inspect launch arguments without starting the process.
    Launch(LaunchArgs),

    /// Install Minecraft version and loader, or catalog content via `modrinth:<slug>`.
    Install(InstallArgs),

    /// Search Modrinth and CurseForge catalogs (mods, resource packs, shaders, modpacks).
    Search(SearchArgs),

    /// Import a `.mrpack`, CurseForge `.zip`, MultiMC/Prism `.zip`, or MQ instance archive.
    Import(ImportArgs),

    /// Worker process for isolated instance installation with JSON progress output.
    #[command(name = "install-worker")]
    InstallWorker(InstallWorkerArgs),

    /// Verify SHA-1 / SHA-512 hashes of all files in an instance using all CPU cores.
    Verify(VerifyArgs),

    /// Display DAG execution plan and Critical Path Analysis for installation.
    Plan(PlanArgs),

    /// Manage authentication profiles (Offline, Ely.by, Microsoft).
    Auth(AuthArgs),

    /// Manage user accounts (Offline, Ely.by, Microsoft).
    Accounts(AccountsArgs),

    /// Manage Minecraft instances (list, create, delete, clone, export, import).
    #[command(alias = "instance")]
    Instances(InstancesArgs),

    /// Manage Java runtimes (list, download Adoptium Temurin JRE 8, 17, 21).
    Java(JavaArgs),

    /// Manage mods: scan, search, install, toggle, update, or delete.
    Mods(ModsArgs),

    /// Install a Modrinth (.mrpack) or CurseForge (.zip) modpack.
    Modpack(ModpackArgs),

    /// Manage world saves: list, backup, restore.
    Worlds(WorldsArgs),

    /// System environment, drivers, Java, network, and disk diagnostics.
    Doctor(DoctorArgs),

    /// Generate pixel-perfect offscreen UI snapshot image for visual QA.
    UiSnapshot(UiSnapshotArgs),

    /// Benchmark multi-core scaling, Amdahl speedup, and per-core CPU utilization.
    Bench(BenchArgs),

    /// Display information about MQ Launcher, author, and official links.
    About,

    /// Check for and apply self-updates from GitHub Releases.
    SelfUpdate(SelfUpdateArgs),

    /// Uninstall MQ Launcher from the system (optionally purging instances and settings with --purge).
    Uninstall(UninstallArgs),
}

#[derive(Args, Debug)]
struct UninstallArgs {
    /// Also delete all user data (instances, mods, worlds, accounts, and settings).
    #[arg(long)]
    purge: bool,

    /// Preview files and directories that would be removed without deleting anything.
    #[arg(long)]
    dry_run: bool,

    /// Skip confirmation prompt.
    #[arg(short = 'y', long)]
    yes: bool,
}

#[derive(Args, Debug)]
struct SelfUpdateArgs {
    /// Only check if an update is available without installing.
    #[arg(long)]
    check: bool,

    /// Include prerelease versions.
    #[arg(long)]
    prerelease: bool,
}

#[derive(Args, Debug)]
struct LaunchArgs {
    /// Instance identifier or name.
    instance: String,

    /// Print command line and environment without launching the game process.
    #[arg(long)]
    dry_run: bool,

    /// Run with an offline profile name (UUID v3 deterministic MD5).
    #[arg(long)]
    offline: Option<String>,

    /// Run with an Ely.by account username.
    #[arg(long)]
    ely: Option<String>,
}

#[derive(Args, Debug)]
struct InstallArgs {
    /// Minecraft version (e.g. "1.21.1") or catalog spec (`modrinth:sodium`, `curseforge:238222`).
    version: String,

    /// Mod loader kind (vanilla, fabric, quilt, forge, neoforge).
    #[arg(long, default_value = "vanilla")]
    loader: String,

    /// Explicit loader version (defaults to latest recommended for the MC version).
    #[arg(long)]
    loader_version: Option<String>,

    /// Custom instance name (defaults to "<version> <loader>").
    #[arg(long)]
    name: Option<String>,

    /// Target instance for catalog content (defaults to the only instance when unambiguous).
    #[arg(long)]
    instance: Option<String>,

    /// Catalog source for content installs (`modrinth` or `curseforge`).
    #[arg(long)]
    source: Option<String>,

    /// Catalog content type: mod, resourcepack, shader, or modpack.
    #[arg(long = "type", default_value = "mod")]
    content_type: String,

    /// Minecraft version filter for catalog content (defaults to the instance version).
    #[arg(long)]
    mc: Option<String>,

    /// Explicit catalog version/file ID for content installs.
    #[arg(long = "project-version")]
    project_version: Option<String>,
}

#[derive(Args, Debug)]
struct SearchArgs {
    /// Search query (empty lists the most popular projects).
    #[arg(default_value = "")]
    query: String,

    /// Content type: mod, resourcepack, shader, or modpack.
    #[arg(long = "type", default_value = "mod")]
    content_type: String,

    /// Catalog source: modrinth, curseforge, or all.
    #[arg(long, default_value = "all")]
    source: String,

    /// Minecraft version filter (e.g. 1.21.1 or 26.1).
    #[arg(long)]
    mc: Option<String>,

    /// Mod loader filter (fabric, quilt, forge, neoforge).
    #[arg(long)]
    loader: Option<String>,

    /// Maximum number of results (1-50).
    #[arg(long, default_value_t = 10)]
    limit: u32,
}

#[derive(Args, Debug)]
struct ImportArgs {
    /// Path to `.mrpack`, CurseForge `.zip`, MultiMC/Prism `.zip`, or MQ instance archive.
    file: PathBuf,

    /// Optional custom instance name.
    #[arg(long)]
    name: Option<String>,
}

#[derive(Args, Debug)]
struct InstallWorkerArgs {
    /// Instance ID to install.
    #[arg(long, short = 'i')]
    instance: String,
}

#[derive(Args, Debug)]
struct VerifyArgs {
    /// Instance identifier or name to verify.
    instance: String,
}

#[derive(Args, Debug)]
struct PlanArgs {
    /// Instance identifier or name.
    instance: String,
}

#[derive(Args, Debug)]
struct AuthArgs {
    #[command(subcommand)]
    action: AuthSubcommand,
}

#[derive(Subcommand, Debug)]
enum AuthSubcommand {
    /// List all configured accounts.
    List,
    /// Create or select an offline player profile.
    Offline { username: String },
    /// Add or login to an account.
    Login(LoginArgs),
    /// Select the active account.
    Select { id: String },
    /// Remove an account.
    Remove { id: String },
}

#[derive(Args, Debug)]
struct LoginArgs {
    /// Create or select an offline player profile.
    #[arg(long)]
    offline: Option<String>,

    /// Authenticate via Ely.by.
    #[arg(long)]
    ely: bool,

    /// Ely.by username or email.
    #[arg(long)]
    username: Option<String>,

    /// Ely.by password.
    #[arg(long)]
    password: Option<String>,

    /// Authenticate via Microsoft Device Code Flow.
    #[arg(long)]
    microsoft: bool,
}

#[derive(Args, Debug)]
struct ModsArgs {
    #[command(subcommand)]
    action: ModsSubcommand,
}

#[derive(Subcommand, Debug)]
enum ModsSubcommand {
    /// Scan instance mods directory with Rayon and display metadata & conflicts.
    Scan { instance: String },

    /// List all mod files in an instance.
    List { instance: String },

    /// Search for mods in Modrinth or CurseForge catalogs.
    Search {
        query: String,
        #[arg(long, default_value = "modrinth")]
        source: String,
        #[arg(long)]
        loader: Option<String>,
        #[arg(long)]
        version: Option<String>,
    },

    /// Install a mod and its required dependencies into an instance.
    Install {
        instance: String,
        project: String,
        #[arg(long)]
        loader: Option<String>,
        #[arg(long)]
        version: Option<String>,
    },

    /// Add a mod into an instance (alias for install).
    Add {
        instance: String,
        project: String,
        #[arg(long)]
        loader: Option<String>,
        #[arg(long)]
        version: Option<String>,
    },

    /// Enable or disable a mod jar (renaming .jar <-> .jar.disabled).
    Toggle { instance: String, file: String },

    /// Delete a mod jar from an instance.
    Delete { instance: String, file: String },

    /// Remove a mod jar from an instance (alias for delete).
    Remove { instance: String, file: String },

    /// Check and apply updates for installed mods via Modrinth.
    Update {
        /// Instance name (optional when exactly one instance exists).
        instance: Option<String>,
        /// Update all outdated mods automatically.
        #[arg(long)]
        all: bool,
    },
}

#[derive(Args, Debug)]
struct InstancesArgs {
    #[command(subcommand)]
    action: InstancesSubcommand,
}

#[derive(Subcommand, Debug)]
enum InstancesSubcommand {
    /// List all configured Minecraft instances.
    List,
    /// Create a new instance with specified version and mod loader.
    Create {
        /// Name of the instance.
        name: String,
        /// Minecraft version (e.g. 1.21.1, 1.20.1).
        #[arg(long)]
        version: String,
        /// Mod loader (vanilla, fabric, quilt, forge, neoforge).
        #[arg(long, default_value = "vanilla")]
        loader: String,
        /// Explicit loader version.
        #[arg(long)]
        loader_version: Option<String>,
    },
    /// Delete an instance and its files.
    #[command(alias = "rm", alias = "remove")]
    Delete {
        /// Instance identifier or name.
        instance: String,
        /// Force deletion without confirmation.
        #[arg(long)]
        force: bool,
    },
    /// Clone an existing instance.
    Clone {
        /// Source instance identifier or name.
        instance: String,
        /// Name for the cloned instance.
        new_name: String,
    },
    /// Export an instance into a portable .zip archive.
    Export {
        /// Instance identifier or name.
        instance: String,
        /// Output .zip path.
        #[arg(long)]
        out: PathBuf,
    },
    /// Import an instance from a .zip archive.
    Import {
        /// Path to .zip archive.
        file: PathBuf,
        /// Optional custom name for the imported instance.
        #[arg(long)]
        name: Option<String>,
    },
}

#[derive(Args, Debug)]
struct JavaArgs {
    #[command(subcommand)]
    action: JavaSubcommand,
}

#[derive(Subcommand, Debug)]
enum JavaSubcommand {
    /// List all discovered Java runtimes on the system.
    List,
    /// Download and install an Adoptium Eclipse Temurin JRE (8, 17, 21).
    Download {
        /// Java major version (8, 17, or 21).
        #[arg(long)]
        version: u32,
    },
}

#[derive(Args, Debug)]
struct AccountsArgs {
    #[command(subcommand)]
    action: AccountsSubcommand,
}

#[derive(Subcommand, Debug)]
enum AccountsSubcommand {
    /// List all configured accounts.
    List,
    /// Add an account (Offline or Ely.by browser flow).
    Add {
        /// Player username (for offline profile).
        #[arg(long)]
        username: Option<String>,
        /// Create an offline account.
        #[arg(long)]
        offline: bool,
        /// Authenticate via Ely.by browser OAuth2.
        #[arg(long)]
        ely: bool,
    },
    /// Select the active account.
    Switch { id: String },
    /// Remove an account.
    Remove { id: String },
}

#[derive(Args, Debug)]
struct WorldsArgs {
    #[command(subcommand)]
    action: WorldsSubcommand,
}

#[derive(Subcommand, Debug)]
enum WorldsSubcommand {
    /// List world saves in an instance.
    List { instance: String },
    /// Create a zip backup of a world.
    Backup {
        instance: String,
        world: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Restore a world from a zip backup archive.
    Restore { instance: String, backup: PathBuf },
}

#[derive(Args, Debug)]
struct UiSnapshotArgs {
    /// Screen to snapshot (instances, detail-mods, shaders, catalog, accounts, settings-matte, settings-light, instances-glass, settings-glass, settings-glass-split, settings-glass-grid, instances-glass-map, instances-glass-ember, all).
    #[arg(long, default_value = "instances")]
    screen: String,

    /// Output PNG file path (or target directory if screen is "all").
    #[arg(long, default_value = "docs/assets/screenshots/01-instances.png")]
    out: PathBuf,

    /// Width of the snapshot viewport in pixels.
    #[arg(long, default_value_t = 1280)]
    width: u32,

    /// Height of the snapshot viewport in pixels.
    #[arg(long, default_value_t = 800)]
    height: u32,

    /// Enable clean demo mode with synthetic data and no personal info.
    #[arg(long)]
    demo: bool,
}

#[derive(Args, Debug)]
struct ModpackArgs {
    #[command(subcommand)]
    action: ModpackSubcommand,
}

#[derive(Subcommand, Debug)]
enum ModpackSubcommand {
    /// Install a .mrpack / CurseForge .zip, or a catalog modpack (`modrinth:<slug>`).
    Install {
        /// File path or catalog slug.
        path_or_slug: String,

        /// Catalog source (file, modrinth, curseforge).
        #[arg(long, default_value = "file")]
        source: String,

        /// Name for the new instance.
        #[arg(long)]
        name: Option<String>,

        /// Minecraft version filter for catalog modpacks.
        #[arg(long)]
        mc: Option<String>,

        /// Mod loader filter for catalog modpacks.
        #[arg(long)]
        loader: Option<String>,

        /// Explicit catalog version/file ID.
        #[arg(long)]
        version: Option<String>,
    },
}

#[derive(Args, Debug)]
struct BenchArgs {
    /// Explicit thread count to benchmark (defaults to 1..N physical cores ladder).
    #[arg(long)]
    threads: Option<usize>,

    /// Quick mode for smoke tests.
    #[arg(long)]
    quick: bool,
}

#[cfg(target_os = "linux")]
#[allow(clippy::unnecessary_cast)]
fn bump_nofile_limit() {
    unsafe {
        let mut rlim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut rlim) == 0 {
            let target = (rlim.rlim_max as u64).min(65536) as libc::rlim_t;
            if rlim.rlim_cur < target {
                rlim.rlim_cur = target;
                let res = libc::setrlimit(libc::RLIMIT_NOFILE, &rlim);
                if res != 0 {
                    tracing::debug!(
                        "Failed to raise RLIMIT_NOFILE: {}",
                        std::io::Error::last_os_error()
                    );
                } else {
                    tracing::debug!(
                        soft = rlim.rlim_cur as u64,
                        hard = rlim.rlim_max as u64,
                        "Raised RLIMIT_NOFILE soft limit"
                    );
                }
            }
        }
    }
}

fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

#[cfg(any(target_os = "windows", test))]
fn should_attach_parent_console(args: &[std::ffi::OsString]) -> bool {
    let Some(first_arg) = args.get(1) else {
        return false;
    };
    !(args.len() == 2
        && (first_arg == "--after-update" || is_mrpack_arg(std::path::Path::new(first_arg))))
}

#[cfg(target_os = "windows")]
fn attach_parent_console_if_cli() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if !should_attach_parent_console(&args) {
        return;
    }

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    const STD_OUTPUT_HANDLE: u32 = 0xFFFF_FFF5; // (DWORD)-11
    const STD_ERROR_HANDLE: u32 = 0xFFFF_FFF4; // (DWORD)-12
    const INVALID_HANDLE_VALUE: isize = -1;

    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
        fn GetStdHandle(n_std_handle: u32) -> isize;
    }

    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        let err = GetStdHandle(STD_ERROR_HANDLE);
        let out_valid = out != 0 && out != INVALID_HANDLE_VALUE;
        let err_valid = err != 0 && err != INVALID_HANDLE_VALUE;
        if !out_valid || !err_valid {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    #[cfg(target_os = "linux")]
    bump_nofile_limit();

    // Must run BEFORE tracing_subscriber and Cli::parse() so `--version`, `--help`,
    // and clap error messages print cleanly in PowerShell/CMD when compiled with
    // windows_subsystem = "windows", without popping up a console when double-clicked.
    #[cfg(target_os = "windows")]
    attach_parent_console_if_cli();

    let cli = Cli::parse();
    if let (Some(_), Some(pack)) = (&cli.command, &cli.open_pack) {
        anyhow::bail!(
            "Нельзя одновременно передавать путь к файлу ({}) и подкоманду",
            pack.display()
        );
    }
    let is_doctor_json = matches!(&cli.command, Some(Commands::Doctor(d)) if d.json);

    // Initialize structured logging with token redaction on stderr so stdout stays clean for JSON output
    let default_filter = if is_doctor_json {
        "error"
    } else {
        "info,wgpu_core=warn,wgpu_hal=warn,naga=warn,mq=info"
    };
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter)),
        )
        .init();
    if cli.after_update {
        mq_update::UpdateManager::clean_old_binary_backups();
        tracing::info!("Started after self-update; cleaned previous binary backup if present");
    }
    #[cfg(feature = "test-hooks")]
    enforce_test_hooks_sandbox(&cli)?;
    let paths = MqPaths::platform_default().context("Failed to initialize platform directories")?;
    paths
        .ensure_dirs()
        .context("Failed to create platform directories")?;
    mq_core::install_panic_hook(&paths);

    let clamped_threads = cli.threads.map(|t| t.clamp(1, 256));

    match cli.command {
        None => {
            let pending_mrpack = match cli.open_pack {
                Some(path) => {
                    let decoded_path = decode_file_path_arg(&path);
                    if !is_mrpack_arg(&decoded_path) {
                        anyhow::bail!(
                            "Неподдерживаемый файл: {}. Ожидается архив .mrpack",
                            decoded_path.display()
                        );
                    }
                    let resolved = strip_windows_verbatim_prefix(
                        std::fs::canonicalize(&decoded_path).unwrap_or(decoded_path),
                    );
                    if try_forward_mrpack_to_running_instance(&paths, &resolved) {
                        return Ok(());
                    }
                    Some(resolved)
                }
                None => None,
            };
            run_desktop_gui(cli.backend, clamped_threads, paths, pending_mrpack)
        }
        Some(Commands::Launch(args)) => cmd_launch(args, paths).await,
        Some(Commands::Install(args)) => cmd_install(args, paths, clamped_threads).await,
        Some(Commands::Search(args)) => cmd_search(args, paths).await,
        Some(Commands::Import(args)) => cmd_import(args, paths).await,
        Some(Commands::InstallWorker(args)) => {
            cmd_install_worker(args, paths, clamped_threads).await
        }
        Some(Commands::Verify(args)) => cmd_verify(args, paths, clamped_threads).await,
        Some(Commands::Plan(args)) => cmd_plan(args, paths).await,
        Some(Commands::Auth(args)) => cmd_auth(args, paths).await,
        Some(Commands::Accounts(args)) => cmd_accounts(args, paths).await,
        Some(Commands::Instances(args)) => cmd_instances(args, paths).await,
        Some(Commands::Java(args)) => cmd_java(args, paths).await,
        Some(Commands::Mods(args)) => cmd_mods(args, paths, clamped_threads).await,
        Some(Commands::Modpack(args)) => cmd_modpack(args, paths, clamped_threads).await,
        Some(Commands::Worlds(args)) => cmd_worlds(args, paths).await,
        Some(Commands::Doctor(args)) => cmd_doctor(args, paths).await,
        Some(Commands::UiSnapshot(args)) => cmd_ui_snapshot(args, paths, clamped_threads).await,
        Some(Commands::Bench(args)) => cmd_bench(args).await,
        Some(Commands::About) => cmd_about().await,
        Some(Commands::SelfUpdate(args)) => cmd_self_update(args).await,
        Some(Commands::Uninstall(args)) => cmd_uninstall(args, paths).await,
    }
}

async fn cmd_about() -> Result<()> {
    println!("MQ Launcher v{} (Solid Edition)", env!("CARGO_PKG_VERSION"));
    println!("Автор: MrQuster");
    println!("Профиль автора: https://github.com/MrQuster");
    println!("Репозиторий:    https://github.com/MrQuster/MQ-Launcher");
    println!("Релизы:         https://github.com/MrQuster/MQ-Launcher/releases");
    println!("Баг-трекер:     https://github.com/MrQuster/MQ-Launcher/issues");
    println!("Лицензия:       MIT License (MrQuster)");
    Ok(())
}

async fn cmd_self_update(args: SelfUpdateArgs) -> Result<()> {
    println!("Проверка обновлений MQ Launcher...");
    let cur_ver = env!("CARGO_PKG_VERSION");
    let mgr = mq_update::UpdateManager::new("MrQuster", "MQ-Launcher");
    let update = mgr.check_latest(cur_ver, args.prerelease).await?;
    match update {
        Some(info) => {
            println!(
                "Найдена новая версия: v{} (текущая: v{})",
                info.version, cur_ver
            );
            if !info.release_notes.is_empty() {
                println!("--- Список изменений ---");
                println!("{}", info.release_notes);
                println!("------------------------");
            }
            if args.check {
                println!("Для установки выполните: mq self-update");
                return Ok(());
            }
            println!("Загрузка и установка обновления...");
            use std::io::Write;
            let installed_path = mgr
                .download_and_install(&info, |done, tot| {
                    if let Some(t) = tot {
                        print!(
                            "\rЗагрузка: {:.1} / {:.1} МБ",
                            done as f32 / 1024.0 / 1024.0,
                            t as f32 / 1024.0 / 1024.0
                        );
                        let _ = std::io::stdout().flush();
                    }
                })
                .await?;
            println!("\nОбновление успешно установлено в {:?}", installed_path);
            println!("Для применения обновления перезапустите MQ Launcher.");
        }
        None => {
            println!("У вас установлена последняя версия v{}", cur_ver);
        }
    }
    Ok(())
}

async fn cmd_uninstall(args: UninstallArgs, paths: MqPaths) -> Result<()> {
    if args.purge
        && !args.yes
        && !args.dry_run
        && std::io::IsTerminal::is_terminal(&std::io::stdin())
    {
        use std::io::Write;
        print!(
            "ВНИМАНИЕ: --purge удалит все инстансы, моды, миры и настройки в {} и {}. Продолжить? [y/N]: ",
            paths.data_dir.display(),
            paths.config_dir.display()
        );
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(
            answer.trim().to_ascii_lowercase().as_str(),
            "y" | "yes" | "д" | "да"
        ) {
            println!("Удаление отменено.");
            return Ok(());
        }
    }

    let outcome = mq_update::UpdateManager::uninstall(
        &paths.data_dir,
        &paths.config_dir,
        &paths.cache_dir,
        args.purge,
        args.dry_run,
    )?;

    if args.dry_run {
        println!("[DRY-RUN] Будут удалены следующие компоненты MQ Launcher:");
    } else {
        println!("Удаление MQ Launcher завершено.");
    }

    if outcome.removed_files.is_empty()
        && outcome.removed_dirs.is_empty()
        && !outcome.spawned_external_uninstaller
    {
        println!("Установленные файлы лаунчера в системе не обнаружены.");
    } else {
        for f in &outcome.removed_files {
            println!("  - файл: {}", f.display());
        }
        for d in &outcome.removed_dirs {
            println!("  - каталог: {}", d.display());
        }
        if outcome.spawned_external_uninstaller {
            println!("  - запущен системный деинсталлятор Windows (unins000.exe)");
        }
    }

    if args.purge {
        if args.dry_run {
            println!(
                "[DRY-RUN] Данные пользователя в {} будут удалены.",
                paths.data_dir.display()
            );
        } else {
            println!(
                "Пользовательские данные и настройки удалены ({}).",
                paths.data_dir.display()
            );
        }
    } else {
        println!(
            "Ваши инстансы, моды, миры и аккаунты сохранены в: {}",
            paths.data_dir.display()
        );
        println!("Для полного удаления данных используйте: mq uninstall --purge");
    }

    Ok(())
}

fn default_cpu_threads() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get().clamp(1, 256))
        .unwrap_or(4)
}

fn resolve_mojang_mock_base_url(paths: &MqPaths) -> Option<String> {
    if let Ok(val) = std::env::var(mq_core::config::ENV_MOJANG_BASE_URL) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    AppConfig::load_or_default(paths)
        .ok()
        .and_then(|c| c.mock_url)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn decode_file_path_arg(path: &std::path::Path) -> PathBuf {
    let raw_str = path.to_string_lossy();
    if raw_str.starts_with("file://") {
        if let Ok(u) = url::Url::parse(&raw_str) {
            if let Ok(p) = u.to_file_path() {
                return p;
            }
        }
        let stripped = raw_str.trim_start_matches("file://");
        let decoded = percent_decode(stripped);
        #[cfg(target_os = "windows")]
        {
            let trimmed = decoded.trim_start_matches('/');
            PathBuf::from(trimmed)
        }
        #[cfg(not(target_os = "windows"))]
        {
            if decoded.starts_with('/') {
                PathBuf::from(decoded)
            } else {
                PathBuf::from(format!("/{}", decoded))
            }
        }
    } else if raw_str.contains('%') {
        PathBuf::from(percent_decode(&raw_str))
    } else {
        path.to_path_buf()
    }
}

fn is_mrpack_arg(path: &std::path::Path) -> bool {
    let decoded = decode_file_path_arg(path);
    decoded
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mrpack"))
}

fn gui_ipc_port_file(paths: &MqPaths) -> PathBuf {
    paths.data_dir.join("gui-ipc.port")
}

fn try_forward_mrpack_to_running_instance(paths: &MqPaths, pack_path: &std::path::Path) -> bool {
    use std::io::Write;
    let port_file = gui_ipc_port_file(paths);
    let Ok(port_str) = std::fs::read_to_string(&port_file) else {
        return false;
    };
    let Ok(port) = port_str.trim().parse::<u16>() else {
        return false;
    };
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) =
        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(250))
    else {
        return false;
    };
    let msg = format!("{}\n", pack_path.to_string_lossy());
    stream.write_all(msg.as_bytes()).is_ok() && stream.flush().is_ok()
}

type MrpackIpcRx = Arc<std::sync::Mutex<std::sync::mpsc::Receiver<PathBuf>>>;

fn start_mrpack_ipc_listener(paths: &MqPaths) -> Option<(MrpackIpcRx, PathBuf)> {
    use std::io::{BufRead, BufReader, Read};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let port_file = gui_ipc_port_file(paths);
    let _ = std::fs::write(&port_file, port.to_string());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let _ = conn.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut reader = BufReader::new(conn.take(8192));
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    let p = decode_file_path_arg(std::path::Path::new(trimmed));
                    if is_mrpack_arg(&p) {
                        let _ = tx.send(p);
                    }
                }
            }
        }
    });
    Some((Arc::new(std::sync::Mutex::new(rx)), port_file))
}

/// Fallback-aware GUI launcher with headless environment detection.
fn run_desktop_gui(
    backend: BackendChoice,
    threads: Option<usize>,
    paths: MqPaths,
    pending_mrpack: Option<PathBuf>,
) -> Result<()> {
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let has_wayland = std::env::var("WAYLAND_DISPLAY").is_ok();
        let has_x11 = std::env::var("DISPLAY").is_ok();

        if !has_wayland && !has_x11 {
            eprintln!(
                "--------------------------------------------------------------------------------"
            );
            eprintln!(
                "Ошибка: Графический интерфейс MQ требует активного дисплея (Wayland или X11)."
            );
            eprintln!(
                "Переменные WAYLAND_DISPLAY и DISPLAY не установлены (работа по SSH / Headless)."
            );
            eprintln!();
            eprintln!("Для работы в терминале используйте подкоманды CLI:");
            eprintln!("  mq --help");
            eprintln!("  mq install <version> [--loader <fabric|quilt|forge|neoforge>]");
            eprintln!("  mq launch <instance> [--dry-run]");
            eprintln!("  mq verify <instance>");
            eprintln!("  mq mods scan <instance>");
            eprintln!("  mq bench");
            eprintln!(
                "--------------------------------------------------------------------------------"
            );
            std::process::exit(1);
        }
    }

    let config = AppConfig::load_or_default(&paths)?;
    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));

    let ipc_listener = start_mrpack_ipc_listener(&paths);
    let ipc_rx = ipc_listener.as_ref().map(|(rx, _)| rx.clone());
    let gui_backend = match backend {
        BackendChoice::Auto => GuiBackend::Auto,
        BackendChoice::Vulkan => GuiBackend::Vulkan,
        BackendChoice::Glow => GuiBackend::Gl,
    };

    println!(
        "[MQ] Запуск графического интерфейса MQ Launcher (Backend: {:?})...",
        gui_backend
    );
    let result = run_gui_with_factory(
        || {
            let mut state = UiState::new(paths.clone(), config.clone(), pool.clone())
                .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { Box::new(e) })?;
            state.pending_mrpack_path = pending_mrpack.clone();
            state.mrpack_ipc_receiver = ipc_rx.clone();
            Ok(state)
        },
        gui_backend,
    )
    .map_err(|e| anyhow::anyhow!("eframe error: {e}"));
    if let Some((_, port_file)) = ipc_listener {
        let _ = std::fs::remove_file(port_file);
    }
    result
}

async fn cmd_launch(args: LaunchArgs, paths: MqPaths) -> Result<()> {
    let mgr = InstanceManager::new(paths.clone());
    let instances = mgr.list_instances().context("Failed to read instances")?;
    let inst = instances
        .into_iter()
        .find(|i| i.id.as_str() == args.instance || i.name == args.instance)
        .ok_or_else(|| anyhow::anyhow!("Инстанс '{}' не найден", args.instance))?;

    let resolved_path = paths
        .instance_dir(inst.id.as_str())
        .join("resolved_version.json");
    if !resolved_path.exists() {
        bail!(
            "Инстанс '{}' ещё не установлен. Выполните: mq install {}",
            inst.name,
            inst.mc_version
        );
    }
    let ver_bytes = std::fs::read(&resolved_path)?;
    let resolved_ver: mq_meta::ResolvedVersion = serde_json::from_slice(&ver_bytes)?;

    let account_store = AccountStore::load_or_default(&paths)?;
    let account = if let Some(nick) = args.offline {
        create_offline_account(&nick)?
    } else if let Some(ely_nick) = args.ely {
        account_store
            .list_accounts()
            .iter()
            .find(|a| a.username == ely_nick && a.kind == AccountKind::ElyBy)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("Аккаунт Ely.by '{}' не найден в хранилище", ely_nick))?
    } else if let Some(active) = account_store.active_account() {
        active.clone()
    } else {
        println!("[MQ] Активный аккаунт не найден. Создан оффлайн-профиль 'Player'.");
        create_offline_account("Player")?
    };

    let managed_java_dir = paths.java_dir();
    let java_runtimes = discover_java_runtimes_with_extra(Some(&managed_java_dir));
    let req_major = required_java_major_for_mc(
        &inst.mc_version,
        Some(resolved_ver.java_version.major_version),
    );
    let local_java = select_java_runtime(&java_runtimes, req_major, inst.java_path.as_deref())
        .ok()
        .filter(|rt| mq_launch::verify_java_executable(&rt.path).is_ok());

    let selected_java = match local_java {
        Some(rt) => rt,
        None if !args.dry_run => {
            println!(
                "[MQ] Подходящая Java {req_major} не найдена локально — автоматическая загрузка..."
            );
            let net = NetEngine::new(NetConfig::default())
                .context("Не удалось инициализировать HTTP-клиент для загрузки Java")?;
            let comp_hint = (!resolved_ver.java_version.component.trim().is_empty())
                .then_some(resolved_ver.java_version.component.as_str());
            let ensured = mq_launch::ensure_java_runtime(
                net.client(),
                &managed_java_dir,
                req_major,
                comp_hint,
                inst.java_path.as_deref(),
            )
            .await
            .with_context(|| format!("Подходящая версия Java {req_major} не найдена"))?;
            println!(
                "[MQ] Java {} ({}) готова: {}",
                ensured.runtime.major_version,
                ensured.runtime.vendor,
                ensured.runtime.path.display()
            );
            ensured.runtime
        }
        None => select_java_runtime(&java_runtimes, req_major, inst.java_path.as_deref())
            .context("Подходящая версия Java не найдена")?,
    };

    let authlib_path = if account.kind == AccountKind::ElyBy {
        let client = ElyByClient::new();
        println!("[MQ] Проверка и загрузка authlib-injector для скинов Ely.by...");
        let path = client.ensure_authlib_injector(&paths).await?;
        Some(path)
    } else {
        None
    };

    let mut extra_secrets = Vec::new();
    for a in account_store.list_accounts() {
        let tok = a.access_token.expose_secret().trim();
        if !tok.is_empty() {
            extra_secrets.push(tok.to_string());
        }
        if let Some(ref rt) = a.refresh_token {
            let rtt = rt.expose_secret().trim();
            if !rtt.is_empty() {
                extra_secrets.push(rtt.to_string());
            }
        }
    }

    let launch_ctx = LaunchContext {
        paths: paths.clone(),
        instance: inst.clone(),
        version: resolved_ver,
        account,
        java_bin: selected_java.path,
        authlib_injector_jar: authlib_path,
        extra_secrets_to_redact: extra_secrets,
    };

    let built_cmd = build_launch_command(&launch_ctx)?;
    let launch_secrets = launch_ctx.collect_secrets();
    let secret_refs: Vec<&str> = launch_secrets.iter().map(String::as_str).collect();

    if args.dry_run {
        println!(
            "--------------------------------------------------------------------------------"
        );
        println!("[MQ DRY RUN] Сформированная командная строка JVM:");
        println!("{}", built_cmd.to_redacted_command_line(&secret_refs));
        println!(
            "--------------------------------------------------------------------------------"
        );
        println!(
            "[MQ DRY RUN] Рабочая директория: {}",
            built_cmd.working_dir.display()
        );
        return Ok(());
    }

    let inst_dir = paths.instance_dir(inst.id.as_str());
    let _ = ensure_prelaunch_assets(&paths, &inst_dir, &launch_ctx.version).await;
    let target_locale = inst.mc_locale.as_deref().unwrap_or("ru_ru");
    let _ = sync_minecraft_options_lang(&inst_dir, target_locale);

    let config = AppConfig::load_or_default(&paths).unwrap_or_default();
    let mut discord_rpc = if config.discord_rpc_enabled {
        let inst_name = inst.name.clone();
        let inst_mc = inst.mc_version.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(mut rpc) = mq_launch::DiscordRpcClient::connect_default() {
                rpc.set_playing_activity(
                    &inst_name,
                    &format!("Minecraft {inst_mc}"),
                    chrono::Utc::now().timestamp() as u64,
                );
                Some(rpc)
            } else {
                None
            }
        })
        .await
        .ok()
        .flatten()
    } else {
        None
    };

    println!(
        "[MQ] Запуск Minecraft ({}) с помощью Java {}...",
        inst.name, selected_java.full_version
    );
    let event_bus = EventBus::new();
    let rx = event_bus.receiver().clone();
    tokio::spawn(async move {
        while let Ok(evt) = rx.recv_async().await {
            if let Event::GameLog(entry) = evt {
                println!("[GAME] {}", entry.line);
            }
        }
    });

    let exit_res = spawn_and_stream_game(
        &built_cmd,
        inst.id.as_str(),
        launch_secrets,
        Some(event_bus),
    )
    .await;
    if let Some(rpc) = discord_rpc.take() {
        let _ = tokio::task::spawn_blocking(move || drop(rpc)).await;
    }
    let exit_status = exit_res?;
    println!("[MQ] Игра завершилась с кодом выхода: {}", exit_status);
    if !exit_status.success() {
        bail!("Процесс игры завершился с ошибкой ({})", exit_status);
    }
    Ok(())
}

async fn cmd_install(args: InstallArgs, paths: MqPaths, threads: Option<usize>) -> Result<()> {
    if let Some((source, project)) = parse_catalog_spec(&args.version, args.source.as_deref())? {
        return cmd_catalog_install(args, source, project, paths, threads).await;
    }
    let loader = parse_loader(&args.loader)?;

    let mgr = InstanceManager::new(paths.clone());
    let inst_name = args
        .name
        .unwrap_or_else(|| format!("{} {}", args.version, loader));
    let inst = mgr.create_instance(
        &inst_name,
        &args.version,
        loader,
        args.loader_version.clone(),
    )?;

    println!(
        "[MQ] Установка инстанса '{}' (MC: {}, Loader: {:?})...",
        inst.name, inst.mc_version, inst.loader
    );
    let inst_dir = paths.instance_dir(inst.id.as_str());

    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));
    let cancel = Arc::new(CancelEpoch::new());
    let bus = EventBus::new();
    let net = Arc::new(NetEngine::with_components(
        NetConfig::default(),
        Arc::new(BufferPool::new()),
        cancel.clone(),
        Some(bus.clone()),
    )?);
    let cas = CasStore::new(paths.clone());

    let req = InstallRequest {
        mc_version: args.version,
        loader,
        loader_version: args.loader_version,
        instance_dir: inst_dir.clone(),
        mock_base_url: resolve_mojang_mock_base_url(&paths),
    };

    let started = Instant::now();
    let summary = install_game(
        &req,
        &paths,
        &net,
        &cas,
        &pool,
        &cancel.snapshot(),
        Some(&bus),
    )
    .await?;

    println!("--------------------------------------------------------------------------------");
    println!(
        "[MQ] Установка успешно завершена за {:.2} с!",
        started.elapsed().as_secs_f64()
    );
    println!("  Установлено библиотек: {}", summary.libraries_installed);
    println!("  Установлено ассетов:    {}", summary.assets_installed);
    println!("  Распаковано нативов:    {}", summary.natives_extracted);
    println!("  Создано hardlink-ов:    {}", summary.hardlinks_created);
    println!(
        "  Загружено байт:         {:.2} MiB",
        summary.bytes_downloaded as f64 / (1024.0 * 1024.0)
    );
    println!("--------------------------------------------------------------------------------");
    Ok(())
}

/// Parses `modrinth:<slug>` / `curseforge:<id>` and the `--source` fallback.
fn parse_catalog_spec(
    spec: &str,
    source_flag: Option<&str>,
) -> Result<Option<(CatalogSource, String)>> {
    let trimmed = spec.trim();
    if let Some(flag) = source_flag.map(str::trim).filter(|s| !s.is_empty()) {
        if !flag.eq_ignore_ascii_case("file") {
            let source = flag.parse::<CatalogSource>()?;
            let project = trimmed
                .split_once(':')
                .map(|(_, rest)| rest)
                .unwrap_or(trimmed)
                .trim()
                .to_owned();
            if project.is_empty() {
                bail!("Не указан slug или ID проекта каталога");
            }
            return Ok(Some((source, project)));
        }
    }
    let Some((prefix, rest)) = trimmed.split_once(':') else {
        return Ok(None);
    };
    if rest.trim().is_empty() {
        return Ok(None);
    }
    match prefix.trim().to_ascii_lowercase().as_str() {
        "modrinth" | "mr" => Ok(Some((CatalogSource::Modrinth, rest.trim().to_owned()))),
        "curseforge" | "cf" => Ok(Some((CatalogSource::CurseForge, rest.trim().to_owned()))),
        _ => Ok(None),
    }
}

fn parse_content_kind(raw: &str) -> Result<ProjectKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "mod" | "mods" => Ok(ProjectKind::Mod),
        "resourcepack" | "resource-pack" | "resourcepacks" | "resource_pack" => {
            Ok(ProjectKind::ResourcePack)
        }
        "shader" | "shaders" | "shaderpack" | "shaderpacks" => Ok(ProjectKind::Shader),
        "modpack" | "modpacks" | "pack" => Ok(ProjectKind::Modpack),
        other => bail!(
            "Неизвестный тип контента '{other}'. Доступные: mod, resourcepack, shader, modpack"
        ),
    }
}

fn parse_source_filter(raw: &str) -> Result<CatalogSourceFilter> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "all" | "все" => Ok(CatalogSourceFilter::All),
        "modrinth" | "mr" => Ok(CatalogSourceFilter::Modrinth),
        "curseforge" | "cf" => Ok(CatalogSourceFilter::CurseForge),
        other => bail!("Неизвестный источник '{other}'. Доступные: modrinth, curseforge, all"),
    }
}

fn parse_loader_filter(raw: &str) -> Option<ModLoaderKind> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fabric" => Some(ModLoaderKind::Fabric),
        "quilt" => Some(ModLoaderKind::Quilt),
        "forge" => Some(ModLoaderKind::Forge),
        "neoforge" => Some(ModLoaderKind::NeoForge),
        _ => None,
    }
}

/// Resolves the target instance for a catalog install. Without `--instance` the only
/// configured instance is used, which keeps the CLI convenient for single-instance setups.
fn resolve_catalog_instance(
    paths: &MqPaths,
    requested: Option<&str>,
) -> Result<(InstanceManifest, String, ModLoaderKind)> {
    let mgr = InstanceManager::new(paths.clone());
    let instances = mgr.list_instances()?;
    let inst = match requested {
        Some(name) => mgr
            .load_instance(name)
            .with_context(|| format!("Инстанс '{name}' не найден"))?,
        None => match instances.as_slice() {
            [only] => only.clone(),
            [] => bail!("Нет инстансов. Создайте инстанс: mq install <версия>"),
            _ => {
                let names = instances
                    .iter()
                    .map(|i| i.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                bail!("Укажите инстанс через --instance. Доступные: {names}");
            }
        },
    };
    let mc = inst.mc_version.clone();
    let loader = inst.loader;
    Ok((inst, mc, loader))
}

async fn search_provider(
    config: &AppConfig,
    source: CatalogSource,
    query: &SearchQuery,
) -> Result<Vec<CatalogHit>> {
    match source {
        CatalogSource::Modrinth => Ok(ModrinthClient::from_config(config)?.search(query).await?),
        CatalogSource::CurseForge => {
            Ok(CurseForgeClient::from_config(config)?.search(query).await?)
        }
    }
}

async fn resolve_plan_for(
    config: &AppConfig,
    source: CatalogSource,
    project: &str,
    mc_version: &str,
    loader: ModLoaderKind,
    kind: ProjectKind,
    version_id: Option<&str>,
) -> Result<DependencyResolutionPlan> {
    let opts = ResolveOptions::new().with_kind(kind);
    let mut plan = match source {
        CatalogSource::Modrinth => {
            let client = ModrinthClient::from_config(config)?;
            resolve_dependency_plan(&client, project, mc_version, loader, &opts).await?
        }
        CatalogSource::CurseForge => {
            let client = CurseForgeClient::from_config(config)?;
            resolve_dependency_plan(&client, project, mc_version, loader, &opts).await?
        }
    };
    if let Some(version_id) = version_id.map(str::trim).filter(|s| !s.is_empty()) {
        let chosen = match source {
            CatalogSource::Modrinth => {
                let client = ModrinthClient::from_config(config)?;
                client.get_version(version_id).await?
            }
            CatalogSource::CurseForge => {
                let client = CurseForgeClient::from_config(config)?;
                let file_id = version_id
                    .parse::<u64>()
                    .with_context(|| format!("Некорректный ID файла CurseForge: {version_id}"))?;
                let mod_id = project
                    .parse::<u64>()
                    .with_context(|| format!("Некорректный ID проекта CurseForge: {project}"))?;
                client.get_mod_file(mod_id, file_id).await?
            }
        };
        if let Some(file) = chosen.primary_file() {
            let root = ResolvedModDownload {
                project_id: chosen.project_id.clone(),
                version_id: chosen.id.clone(),
                filename: file.filename.clone(),
                url: file.download_url().unwrap_or("").to_owned(),
                size: file.size,
                sha1: file.sha1,
                sha512: file.sha512,
                is_dependency: false,
            };
            if let Some(existing) = plan
                .downloads
                .iter_mut()
                .rev()
                .find(|d| d.project_id == chosen.project_id || d.project_id == project)
            {
                *existing = root;
            } else {
                plan.downloads.push(root);
            }
        }
    }
    Ok(plan)
}

async fn cmd_catalog_install(
    args: InstallArgs,
    source: CatalogSource,
    project: String,
    paths: MqPaths,
    threads: Option<usize>,
) -> Result<()> {
    let kind = parse_content_kind(&args.content_type)?;
    if kind == ProjectKind::Modpack {
        bail!("Для сборок используйте: mq modpack install {source}:{project}");
    }
    let (inst, default_mc, default_loader) =
        resolve_catalog_instance(&paths, args.instance.as_deref())?;
    let mc_version = args.mc.clone().unwrap_or(default_mc);
    let loader = parse_loader_filter(&args.loader).unwrap_or(default_loader);
    let config = AppConfig::load_or_default(&paths)?;

    println!(
        "[MQ] Поиск '{}' в {} (MC {}, загрузчик {:?})...",
        project, source, mc_version, loader
    );
    let plan = resolve_plan_for(
        &config,
        source,
        &project,
        &mc_version,
        loader,
        kind,
        args.project_version.as_deref(),
    )
    .await?;

    let downloadable: Vec<ResolvedModDownload> = plan
        .downloads
        .iter()
        .filter(|d| !d.is_download_blocked())
        .cloned()
        .collect();
    if !plan.optional_dependencies.is_empty() {
        println!("Необязательные зависимости (не выбраны):");
        for opt in &plan.optional_dependencies {
            println!(
                "  - {} (требуется проектом {})",
                opt.project_id.as_deref().unwrap_or("?"),
                opt.required_by_project_id
            );
        }
    }
    if !plan.blocked_downloads.is_empty() {
        println!(
            "Файлов, требующих ручной загрузки: {}",
            plan.blocked_downloads.len()
        );
        for b in &plan.blocked_downloads {
            println!("  - {} -> {}", b.filename, b.webpage_url);
        }
    }
    if downloadable.is_empty() {
        bail!("Нет доступных для автоматической загрузки файлов");
    }

    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));
    let cancel = Arc::new(CancelEpoch::new());
    let bus = EventBus::new();
    let net = Arc::new(NetEngine::with_components(
        NetConfig::default(),
        Arc::new(BufferPool::new()),
        cancel.clone(),
        Some(bus),
    )?);
    let _ = pool;
    let source_lock = match source {
        CatalogSource::Modrinth => LockSource::Modrinth,
        CatalogSource::CurseForge => LockSource::CurseForge,
    };
    let installed = mq_mods::install_resolved_content(
        &downloadable,
        &paths.instance_dir(inst.id.as_str()),
        kind,
        source_lock,
        &paths,
        &net,
        &cancel.snapshot(),
    )
    .await?;
    println!(
        "[MQ] Установлено файлов: {} в инстанс '{}'",
        installed.len(),
        inst.name
    );
    for path in &installed {
        println!("  + {}", path.display());
    }
    Ok(())
}

async fn cmd_search(args: SearchArgs, paths: MqPaths) -> Result<()> {
    let kind = parse_content_kind(&args.content_type)?;
    let filter = parse_source_filter(&args.source)?;
    let config = AppConfig::load_or_default(&paths)?;
    let limit = args.limit.clamp(1, 50);
    let mut query = SearchQuery::new(&args.query)
        .with_project_kind(kind)
        .with_limit(limit);
    if let Some(mc) = args.mc.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        query = query.with_mc_version(mc);
    }
    if let Some(loader) = args.loader.as_deref().and_then(parse_loader_filter) {
        query = query.with_loader(loader);
    }

    let mut hits = Vec::new();
    if matches!(
        filter,
        CatalogSourceFilter::All | CatalogSourceFilter::Modrinth
    ) {
        match search_provider(&config, CatalogSource::Modrinth, &query).await {
            Ok(mut h) => hits.append(&mut h),
            Err(e) if filter == CatalogSourceFilter::All => {
                eprintln!("[MQ] Modrinth недоступен: {e}");
            }
            Err(e) => return Err(e),
        }
    }
    if matches!(
        filter,
        CatalogSourceFilter::All | CatalogSourceFilter::CurseForge
    ) {
        match search_provider(&config, CatalogSource::CurseForge, &query).await {
            Ok(mut h) => hits.append(&mut h),
            Err(e) if filter == CatalogSourceFilter::All => {
                eprintln!("[MQ] CurseForge недоступен (нужен личный ключ): {e}");
            }
            Err(e) => return Err(e),
        }
    }
    hits.sort_by_key(|a| std::cmp::Reverse(a.downloads));
    hits.truncate(limit as usize);
    if hits.is_empty() {
        println!("[MQ] Ничего не найдено.");
        return Ok(());
    }
    println!("--------------------------------------------------------------------------------");
    for hit in hits {
        println!(
            "* {} [{}] ({}) — загрузок: {}",
            hit.title, hit.source, hit.slug, hit.downloads
        );
        println!("  ID: {} | Автор: {}", hit.project_id, hit.author);
        println!("  {}", hit.description);
    }
    println!("--------------------------------------------------------------------------------");
    println!("Установка: mq install <source>:<slug> --instance <имя>");
    Ok(())
}

async fn cmd_import(args: ImportArgs, paths: MqPaths) -> Result<()> {
    let outcome = mq_instances::import_instance_archive_detailed(
        &args.file,
        &paths.instances_dir(),
        args.name.as_deref(),
    )?;
    println!(
        "[MQ] Импортирован инстанс '{}' (ID: {}, формат: {:?})",
        outcome.manifest.name,
        outcome.manifest.id.as_str(),
        outcome.format
    );
    if !outcome.ignored_dangerous_hooks.is_empty() {
        println!(
            "[MQ] Внимание: опасные hook-команды проигнорированы: {}",
            outcome.ignored_dangerous_hooks.join(", ")
        );
    }
    Ok(())
}

async fn cmd_install_worker(
    args: InstallWorkerArgs,
    paths: MqPaths,
    threads: Option<usize>,
) -> Result<()> {
    use std::io::Write;

    let mgr = InstanceManager::new(paths.clone());
    let inst = mgr
        .load_instance(&args.instance)
        .with_context(|| format!("Failed to find instance with ID '{}'", args.instance))?;

    let mut journal = InstallJournal::start(
        &paths,
        inst.id.as_str(),
        &inst.mc_version,
        &inst.loader.to_string(),
        "Инициализация",
    )?;

    let inst_dir = paths.instance_dir(inst.id.as_str());
    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));
    let cancel = Arc::new(CancelEpoch::new());
    let bus = EventBus::new();
    let net = Arc::new(NetEngine::with_components(
        NetConfig::default(),
        Arc::new(BufferPool::new()),
        cancel.clone(),
        Some(bus.clone()),
    )?);
    let cas = CasStore::new(paths.clone());

    let req = InstallRequest {
        mc_version: inst.mc_version.clone(),
        loader: inst.loader,
        loader_version: inst.loader_version.clone(),
        instance_dir: inst_dir,
        mock_base_url: resolve_mojang_mock_base_url(&paths),
    };

    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let bus_rx = bus.receiver().clone();
    let journal_update_handle = tokio::spawn(async move {
        loop {
            tokio::select! {
                biased;
                _ = &mut stop_rx => {
                    while let Ok(event) = bus_rx.try_recv() {
                        if let Ok(json) = serde_json::to_string(&event) {
                            println!("{json}");
                            let _ = std::io::stdout().flush();
                        }
                    }
                    break;
                }
                res = bus_rx.recv_async() => {
                    match res {
                        Ok(event) => {
                            if let Ok(json) = serde_json::to_string(&event) {
                                println!("{json}");
                                let _ = std::io::stdout().flush();
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
        }
    });

    let started = Instant::now();
    let install_res = install_game(
        &req,
        &paths,
        &net,
        &cas,
        &pool,
        &cancel.snapshot(),
        Some(&bus),
    )
    .await;

    let _ = stop_tx.send(());
    let _ = journal_update_handle.await;

    match install_res {
        Ok(summary) => {
            journal.mark_closed(&paths)?;
            let success_json = serde_json::json!({
                "type": "completed",
                "instance_id": inst.id.as_str(),
                "elapsed_secs": started.elapsed().as_secs_f64(),
                "libraries_installed": summary.libraries_installed,
                "assets_installed": summary.assets_installed,
                "natives_extracted": summary.natives_extracted,
                "hardlinks_created": summary.hardlinks_created,
                "bytes_downloaded": summary.bytes_downloaded,
                "elapsed_ms": summary.elapsed_ms,
            });
            println!("{success_json}");
            let _ = std::io::stdout().flush();
            Ok(())
        }
        Err(err) => {
            let err_msg = err.to_string();
            let _ = journal.record_error(&paths, &err_msg);
            let error_json = serde_json::json!({
                "type": "error",
                "instance_id": inst.id.as_str(),
                "message": err_msg,
            });
            println!("{error_json}");
            let _ = std::io::stdout().flush();
            Err(err.into())
        }
    }
}

async fn cmd_verify(args: VerifyArgs, paths: MqPaths, threads: Option<usize>) -> Result<()> {
    let mgr = InstanceManager::new(paths.clone());
    let instances = mgr.list_instances()?;
    let inst = instances
        .into_iter()
        .find(|i| i.id.as_str() == args.instance || i.name == args.instance)
        .ok_or_else(|| anyhow::anyhow!("Инстанс '{}' не найден", args.instance))?;

    let inst_dir = paths.instance_dir(inst.id.as_str());
    let ver_path = inst_dir.join("resolved_version.json");
    if !ver_path.exists() {
        bail!("Файл resolved_version.json не найден. Сначала выполните mq install.");
    }
    let ver_bytes = std::fs::read(&ver_path)?;
    let ver: mq_meta::ResolvedVersion = serde_json::from_slice(&ver_bytes)?;

    let asset_index_path = paths
        .assets_dir()
        .join("indexes")
        .join(format!("{}.json", ver.asset_index.id));
    let asset_bytes = std::fs::read(&asset_index_path)?;
    let asset_index: mq_meta::AssetIndex = serde_json::from_slice(&asset_bytes)?;

    let targets = collect_instance_verify_targets(&paths, &inst_dir, &ver, &asset_index);
    println!(
        "[MQ] Найдено {} файлов для глубокой проверки хэшей (SHA-1 / SHA-512)...",
        targets.len()
    );

    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));
    let cancel = Arc::new(CancelEpoch::new());
    let bus = EventBus::new();

    let started = Instant::now();
    let report = verify_files_parallel(&targets, &pool, &cancel.snapshot(), Some(&bus)).await?;

    let elapsed = started.elapsed().as_secs_f64();
    let total_mib = report.total_bytes_hashed as f64 / (1024.0 * 1024.0);
    println!("--------------------------------------------------------------------------------");
    println!("[MQ] Верификация хэшей завершена за {:.2} с!", elapsed);
    println!("  Проверено файлов:      {}", report.total_files);
    println!("  Успешно подтверждено:  {}", report.verified_ok);
    println!("  Повреждено:            {}", report.corrupted_files.len());
    println!("  Отсутствует:           {}", report.missing_files.len());
    println!(
        "  Объём данных:          {:.2} MiB ({:.2} MiB/s)",
        total_mib,
        if elapsed > 0.0 {
            total_mib / elapsed
        } else {
            0.0
        }
    );
    println!("--------------------------------------------------------------------------------");
    if !report.corrupted_files.is_empty() || !report.missing_files.is_empty() {
        bail!("Обнаружены повреждённые или недостающие файлы! Запустите mq install для восстановления.");
    }
    Ok(())
}

async fn cmd_plan(args: PlanArgs, paths: MqPaths) -> Result<()> {
    let mgr = InstanceManager::new(paths);
    let instances = mgr.list_instances()?;
    let inst = instances
        .into_iter()
        .find(|i| i.id.as_str() == args.instance || i.name == args.instance)
        .ok_or_else(|| anyhow::anyhow!("Инстанс '{}' не найден", args.instance))?;

    let plan = build_game_install_dag_plan(&inst.mc_version, inst.loader, 110, 3200, true)?;

    println!("--------------------------------------------------------------------------------");
    println!(
        "[MQ DAG PLAN] Анализ критического пути установки инстанса '{}':",
        inst.name
    );
    println!("  Версия Minecraft:     {}", inst.mc_version);
    println!("  Модлоадер:            {:?}", inst.loader);
    println!("  Всего узлов в DAG:    {}", plan.nodes().len());
    println!("  Топологических волн:  {}", plan.waves().len());
    println!("  Критический путь (волны выполнения):");
    for (i, wave) in plan.waves().iter().enumerate() {
        println!("    Волна {}: {:?}", i, wave);
    }
    println!("--------------------------------------------------------------------------------");
    Ok(())
}

async fn cmd_auth(args: AuthArgs, paths: MqPaths) -> Result<()> {
    let mut store = AccountStore::load_or_default(&paths)?;
    let config = AppConfig::load_or_default(&paths)?;

    match args.action {
        AuthSubcommand::Offline { username } => {
            let acc = create_offline_account(&username)?;
            store.upsert_account(acc.clone(), true);
            store.save(&paths)?;
            println!(
                "[MQ] Создан и выбран оффлайн-профиль: '{}' (UUID: {})",
                acc.username, acc.uuid
            );
        }
        AuthSubcommand::List => {
            let accounts = store.list_accounts();
            println!(
                "--------------------------------------------------------------------------------"
            );
            println!("Сохранённые аккаунты MQ ({}) :", accounts.len());
            for acc in accounts {
                let active_marker = if store
                    .active_account()
                    .map(|a| a.id == acc.id)
                    .unwrap_or(false)
                {
                    "[АКТИВЕН]"
                } else {
                    "        "
                };
                println!(
                    "  {} {} | {:<9} | UUID: {}",
                    active_marker,
                    acc.username,
                    format!("{:?}", acc.kind),
                    acc.uuid
                );
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        AuthSubcommand::Login(login) => {
            if let Some(nick) = login.offline {
                let acc = create_offline_account(&nick)?;
                store.upsert_account(acc.clone(), true);
                store.save(&paths)?;
                println!(
                    "[MQ] Создан и выбран оффлайн-профиль: '{}' (UUID: {})",
                    acc.username, acc.uuid
                );
            } else if login.ely {
                let user = login
                    .username
                    .ok_or_else(|| anyhow::anyhow!("Укажите --username для Ely.by"))?;
                let pass = login
                    .password
                    .ok_or_else(|| anyhow::anyhow!("Укажите --password для Ely.by"))?;
                println!("[MQ] Авторизация на authserver.ely.by...");
                let client = ElyByClient::new();
                let acc = client.authenticate(&user, &pass, None, None).await?;
                store.upsert_account(acc.clone(), true);
                store.save(&paths)?;
                println!(
                    "[MQ] Успешный вход через Ely.by! Выбран аккаунт '{}'.",
                    acc.username
                );
            } else if login.microsoft {
                let client_id = resolve_ms_client_id(&config)?;
                println!("[MQ] Запуск Microsoft Device Code Flow авторизации...");
                let client = MsaClient::new()?;
                let prompt = client.start_device_code_flow(&client_id).await?;
                println!("--------------------------------------------------------------------------------");
                println!("1. Откройте в браузере: {}", prompt.verification_uri);
                println!("2. Введите код:         {}", prompt.user_code);
                println!("Ожидание подтверждения авторизации...");
                println!("--------------------------------------------------------------------------------");
                let acc = client.poll_and_complete_login(&client_id, &prompt).await?;
                store.upsert_account(acc.clone(), true);
                store.save(&paths)?;
                println!(
                    "[MQ] Вход через Microsoft выполнен успешно! Аккаунт '{}' сохранён.",
                    acc.username
                );
            } else {
                bail!("Укажите метод авторизации: --offline <nick>, --ely, или --microsoft");
            }
        }
        AuthSubcommand::Select { id } => {
            store.select_account(&id)?;
            store.save(&paths)?;
            println!("[MQ] Активный аккаунт переключен на: {}", id);
        }
        AuthSubcommand::Remove { id } => {
            if !store.remove_account(&id) {
                bail!("Аккаунт '{}' не найден", id);
            }
            store.save(&paths)?;
            println!("[MQ] Аккаунт '{}' удалён.", id);
        }
    }
    Ok(())
}

async fn cmd_mods(args: ModsArgs, paths: MqPaths, threads: Option<usize>) -> Result<()> {
    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));
    let cancel = Arc::new(CancelEpoch::new());

    match args.action {
        ModsSubcommand::Scan { instance } => {
            let mgr = InstanceManager::new(paths.clone());
            let inst = mgr.load_instance(&instance)?;
            let mods_dir = paths.instance_dir(inst.id.as_str()).join("mods");
            if !mods_dir.exists() {
                bail!("Директория модов не существует: {}", mods_dir.display());
            }
            println!(
                "[MQ] Многопоточное Rayon-сканирование модов в {}...",
                mods_dir.display()
            );
            let report = scan_mods_directory(&mods_dir, &pool, &cancel.snapshot()).await?;

            println!(
                "--------------------------------------------------------------------------------"
            );
            println!(
                "Обнаружено модов: {} (за {:.2} мс)",
                report.mods.len(),
                report.scan_duration_ms
            );
            for m in &report.mods {
                let status = if m.enabled { "ВКЛ " } else { "ВЫКЛ" };
                println!(
                    "  [{}] {:<28} v{:<10} ({})",
                    status, m.name, m.version, m.file_name
                );
            }
            if !report.conflicts.is_empty() {
                println!("\nВнимание! Обнаружены конфликты / дубликаты:");
                for c in &report.conflicts {
                    match c {
                        ModConflict::DuplicateModId { mod_id, files } => {
                            println!("  Дубликат mod_id '{}' в файлах: {:?}", mod_id, files);
                        }
                        ModConflict::MissingDependency {
                            mod_id,
                            file_name,
                            required_dep,
                        } => {
                            println!(
                                "  Мод '{}' ({}) требует отсутствующий: {}",
                                mod_id, file_name, required_dep
                            );
                        }
                        ModConflict::IncompatibleMod {
                            mod_id,
                            file_name,
                            conflicting_mod,
                        } => {
                            println!(
                                "  Мод '{}' ({}) несовместим с модом '{}'",
                                mod_id, file_name, conflicting_mod
                            );
                        }
                    }
                }
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        ModsSubcommand::Search {
            query,
            source,
            loader,
            version,
        } => {
            println!("[MQ] Поиск '{}' в каталоге {}...", query, source);
            let mut s_query = SearchQuery::new(&query).with_project_kind(ProjectKind::Mod);
            if let Some(ver) = version {
                s_query = s_query.with_mc_version(ver);
            }
            if let Some(ldr) = loader.and_then(|l| match l.to_lowercase().as_str() {
                "fabric" => Some(ModLoaderKind::Fabric),
                "quilt" => Some(ModLoaderKind::Quilt),
                "forge" => Some(ModLoaderKind::Forge),
                "neoforge" => Some(ModLoaderKind::NeoForge),
                _ => None,
            }) {
                s_query = s_query.with_loader(ldr);
            }

            let hits = if source.eq_ignore_ascii_case("modrinth") {
                let client = ModrinthClient::new()?;
                client.search(&s_query).await?
            } else {
                let config = AppConfig::load_or_default(&paths)?;
                let cf_client = CurseForgeClient::from_config(&config)?;
                cf_client.search(&s_query).await?
            };

            println!(
                "--------------------------------------------------------------------------------"
            );
            for hit in hits {
                println!("* {} ({})", hit.title, hit.slug);
                println!("  {}", hit.description);
                println!("  Загрузок: {} | Автор: {}", hit.downloads, hit.author);
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        ModsSubcommand::Install {
            instance,
            project,
            loader,
            version,
        } => {
            let mgr = InstanceManager::new(paths.clone());
            let inst = mgr.load_instance(&instance)?;
            let inst_dir = paths.instance_dir(inst.id.as_str());
            let mc_ver = version.unwrap_or_else(|| inst.mc_version.clone());
            let mod_loader = if let Some(l) = loader {
                parse_loader(&l)?
            } else {
                inst.loader
            };

            println!(
                "[MQ] Авто-разрешение зависимостей и установка мода '{}'...",
                project
            );
            let client = ModrinthClient::new()?;
            let downloads =
                resolve_mod_with_dependencies(&client, &project, mc_ver.as_str(), mod_loader)
                    .await?;

            let net = Arc::new(NetEngine::new(NetConfig::default())?);
            let installed = mq_mods::install_resolved_content(
                &downloads,
                &inst_dir,
                mq_mods::ProjectKind::Mod,
                mq_mods::LockSource::Modrinth,
                &paths,
                &net,
                &cancel.snapshot(),
            )
            .await?;
            let successful_count = installed.len();

            println!(
                "--------------------------------------------------------------------------------"
            );
            println!(
                "[MQ] Успешно установлено модов (с зависимостями): {}",
                successful_count
            );
            for d in &downloads {
                let role = if d.is_dependency {
                    "Зависимость"
                } else {
                    "Основной мод"
                };
                println!("  + [{}] {} ({})", role, d.filename, d.project_id);
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        ModsSubcommand::Toggle { instance, file } => {
            let mgr = InstanceManager::new(paths.clone());
            let inst = mgr.load_instance(&instance)?;
            let mods_dir = paths.instance_dir(inst.id.as_str()).join("mods");
            let new_name = toggle_mod(&mods_dir, &file)?;
            println!("[MQ] Мод переключен: {} -> {}", file, new_name.display());
        }
        ModsSubcommand::Delete { instance, file } => {
            let mgr = InstanceManager::new(paths.clone());
            let inst = mgr.load_instance(&instance)?;
            let mods_dir = paths.instance_dir(inst.id.as_str()).join("mods");
            delete_mod(&mods_dir, &file)?;
            println!("[MQ] Мод '{}' удален.", file);
        }
        ModsSubcommand::List { instance } => {
            let mgr = InstanceManager::new(paths.clone());
            let inst = mgr.load_instance(&instance)?;
            let mods_dir = paths.instance_dir(inst.id.as_str()).join("mods");
            if !mods_dir.exists() {
                println!("Папка mods/ отсутствует в инстансе '{}'.", inst.name);
                return Ok(());
            }
            let entries = std::fs::read_dir(&mods_dir)?;
            println!(
                "--------------------------------------------------------------------------------"
            );
            println!("{:<8} {:<42} РАЗМЕР", "СТАТУС", "ИМЯ ФАЙЛА");
            println!(
                "--------------------------------------------------------------------------------"
            );
            let mut count = 0;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".jar") || name.ends_with(".jar.disabled") {
                    let status = if name.ends_with(".disabled") {
                        "ВЫКЛ"
                    } else {
                        "ВКЛ"
                    };
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    println!(
                        "{:<8} {:<42} {:.2} MiB",
                        status,
                        name,
                        size as f64 / (1024.0 * 1024.0)
                    );
                    count += 1;
                }
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
            println!("Всего модов в инстансе '{}': {}", inst.name, count);
        }
        ModsSubcommand::Add {
            instance,
            project,
            loader,
            version,
        } => {
            return Box::pin(cmd_mods(
                ModsArgs {
                    action: ModsSubcommand::Install {
                        instance,
                        project,
                        loader,
                        version,
                    },
                },
                paths,
                threads,
            ))
            .await;
        }
        ModsSubcommand::Remove { instance, file } => {
            return Box::pin(cmd_mods(
                ModsArgs {
                    action: ModsSubcommand::Delete { instance, file },
                },
                paths,
                threads,
            ))
            .await;
        }
        ModsSubcommand::Update { instance, all } => {
            let (inst, _, _) = resolve_catalog_instance(&paths, instance.as_deref())?;
            let mods_dir = paths.instance_dir(inst.id.as_str()).join("mods");
            if !mods_dir.exists() {
                println!("Папка mods/ отсутствует в инстансе '{}'.", inst.name);
                return Ok(());
            }
            println!("[MQ] Хэширование установленных модов и проверка обновлений на Modrinth...");
            let mut jar_hashes = Vec::new();
            let mut hash_to_file = std::collections::HashMap::new();
            for entry in std::fs::read_dir(&mods_dir)?.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name.ends_with(".jar") && !name.ends_with(".disabled") {
                    if let Ok(bytes) = std::fs::read(&path) {
                        use sha1::{Digest, Sha1};
                        let mut hasher = Sha1::new();
                        hasher.update(&bytes);
                        let hex_hash = hex::encode(hasher.finalize());
                        jar_hashes.push(hex_hash.clone());
                        hash_to_file.insert(hex_hash, (name, path));
                    }
                }
            }

            if jar_hashes.is_empty() {
                println!("[MQ] В инстансе нет установленных .jar модов.");
                return Ok(());
            }

            let config = AppConfig::load_or_default(&paths)?;
            let client = ModrinthClient::from_config(&config)?;
            let updates = client
                .check_version_updates(&jar_hashes, inst.loader, &inst.mc_version)
                .await?;

            if updates.is_empty() {
                println!(
                    "[MQ] Все {} модов имеют актуальные версии!",
                    jar_hashes.len()
                );
                return Ok(());
            }

            println!(
                "--------------------------------------------------------------------------------"
            );
            println!("[MQ] Найдено доступных обновлений: {}", updates.len());
            println!(
                "--------------------------------------------------------------------------------"
            );
            for (old_hash, new_ver) in &updates {
                if let Some((old_name, old_path)) = hash_to_file.get(old_hash) {
                    let new_file = new_ver
                        .files
                        .iter()
                        .find(|f| f.primary)
                        .or_else(|| new_ver.files.first());
                    if let Some(file_info) = new_file {
                        println!(
                            "  * {} -> {} (версия: {})",
                            old_name, file_info.filename, new_ver.version_number
                        );
                        if all {
                            println!("    Загрузка {}...", file_info.filename);
                            let new_path =
                                mq_core::resolve_safe_path(&mods_dir, &file_info.filename)?;
                            let validated_url =
                                mq_mods::zip_safe::validate_download_url(&file_info.url)?;
                            let resp = reqwest::get(validated_url.as_str())
                                .await?
                                .error_for_status()?;
                            let bytes = resp.bytes().await?;

                            if let Some(ref exp_sha1) = file_info.sha1 {
                                use sha1::{Digest, Sha1};
                                let mut hasher = Sha1::new();
                                hasher.update(&bytes);
                                let actual_sha1 = hex::encode(hasher.finalize());
                                if !actual_sha1.eq_ignore_ascii_case(&exp_sha1.to_hex()) {
                                    bail!(
                                        "Несовпадение SHA-1 для {}: ожидалось {}, получено {}",
                                        file_info.filename,
                                        exp_sha1,
                                        actual_sha1
                                    );
                                }
                            }
                            if let Some(ref exp_sha512) = file_info.sha512 {
                                use sha2::{Digest, Sha512};
                                let mut hasher = Sha512::new();
                                hasher.update(&bytes);
                                let actual_sha512 = hex::encode(hasher.finalize());
                                if !actual_sha512.eq_ignore_ascii_case(&exp_sha512.to_hex()) {
                                    bail!(
                                        "Несовпадение SHA-512 для {}: ожидалось {}, получено {}",
                                        file_info.filename,
                                        exp_sha512,
                                        actual_sha512
                                    );
                                }
                            }

                            mq_core::platform::atomic_write(&new_path, &bytes)?;

                            let same_file = {
                                #[cfg(target_os = "windows")]
                                {
                                    old_path
                                        .to_string_lossy()
                                        .eq_ignore_ascii_case(&new_path.to_string_lossy())
                                }
                                #[cfg(not(target_os = "windows"))]
                                {
                                    old_path == &new_path
                                }
                            };
                            if !same_file && old_path.exists() {
                                let _ = std::fs::remove_file(old_path);
                            }
                            println!("    [OK] Обновлено: {}", file_info.filename);
                        }
                    }
                }
            }
            if !all {
                println!(
                    "--------------------------------------------------------------------------------"
                );
                println!(
                    "[MQ] Для применения всех обновлений выполните: mq mods update {} --all",
                    inst.name
                );
            }
        }
    }
    Ok(())
}

/// Downloads a catalog modpack archive (`.mrpack` / CurseForge `.zip`) into the temp dir.
async fn download_catalog_modpack(
    config: &AppConfig,
    source: CatalogSource,
    project: &str,
    mc: Option<&str>,
    loader: Option<ModLoaderKind>,
    version_id: Option<&str>,
    paths: &MqPaths,
) -> Result<PathBuf> {
    let versions: Vec<ProjectVersion> = match source {
        CatalogSource::Modrinth => {
            ModrinthClient::from_config(config)?
                .get_versions(project, mc, loader)
                .await?
        }
        CatalogSource::CurseForge => {
            CurseForgeClient::from_config(config)?
                .get_versions(project, mc, loader)
                .await?
        }
    };
    let version = match version_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => versions
            .into_iter()
            .find(|v| v.id == id)
            .with_context(|| format!("Версия сборки '{id}' не найдена"))?,
        None => versions
            .into_iter()
            .next()
            .context("У проекта нет версий, совместимых с фильтрами")?,
    };
    let file = version
        .primary_file()
        .context("У версии сборки нет файлов")?;
    let url = file.download_url().with_context(|| {
        format!(
            "Автор запретил автоматическую загрузку сборки. Скачайте вручную: {}",
            version.name
        )
    })?;
    if !mq_mods::is_allowed_content_download_url(url) {
        bail!("Адрес скачивания сборки не входит в список разрешённых: {url}");
    }
    if file.size > 512 * 1024 * 1024 {
        bail!("Файл сборки слишком большой ({} байт)", file.size);
    }
    let name = std::path::Path::new(&file.filename)
        .file_name()
        .and_then(|n| n.to_str())
        .context("Недопустимое имя файла сборки")?
        .to_owned();
    let dir = paths.temp_dir().join("catalog-packs");
    tokio::fs::create_dir_all(&dir).await?;
    let dest = dir.join(&name);
    println!("[MQ] Загрузка сборки '{}' ({})...", version.name, name);
    let bytes = reqwest::get(url).await?.error_for_status()?.bytes().await?;
    tokio::fs::write(&dest, &bytes).await?;
    Ok(dest)
}

async fn cmd_modpack(args: ModpackArgs, paths: MqPaths, threads: Option<usize>) -> Result<()> {
    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));
    let cancel = Arc::new(CancelEpoch::new());
    let bus = EventBus::new();
    let net = Arc::new(NetEngine::with_components(
        NetConfig::default(),
        Arc::new(BufferPool::new()),
        cancel.clone(),
        Some(bus.clone()),
    )?);

    match args.action {
        ModpackSubcommand::Install {
            path_or_slug,
            source,
            name,
            mc,
            loader,
            version,
        } => {
            let config = AppConfig::load_or_default(&paths)?;
            let pack_path = if let Some((catalog_source, project)) =
                parse_catalog_spec(&path_or_slug, Some(&source))?
            {
                let loader = loader.as_deref().and_then(parse_loader_filter);
                download_catalog_modpack(
                    &config,
                    catalog_source,
                    &project,
                    mc.as_deref(),
                    loader,
                    version.as_deref(),
                    &paths,
                )
                .await?
            } else {
                let path = PathBuf::from(&path_or_slug);
                if !path.exists() {
                    bail!("Файл модпака не найден: {}", path.display());
                }
                path
            };

            let raw_name = name.unwrap_or_else(|| {
                pack_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Modpack")
                    .to_string()
            });
            let trimmed_name = raw_name.trim();
            if trimmed_name.is_empty() {
                bail!("Имя инстанса не может быть пустым");
            }
            let slug = InstanceId::sanitize_slug(trimmed_name);
            if slug.as_str().is_empty() {
                bail!("Некорректное имя инстанса '{}'", raw_name);
            }
            let inst_dir = paths.instance_dir(slug.as_str());

            println!("[MQ] Установка сборки модпака '{}'...", trimmed_name);
            let started = Instant::now();

            let cf_client = CurseForgeClient::from_config(&config).ok();

            let (mc_ver, ldr, ldr_ver) = if is_mrpack_arg(&pack_path) {
                let outcome = install_mrpack(
                    &pack_path,
                    &inst_dir,
                    &paths,
                    &net,
                    &pool,
                    &cancel.snapshot(),
                    Some(&bus),
                )
                .await?;

                println!("--------------------------------------------------------------------------------");
                println!(
                    "[MQ] Сборка Modrinth .mrpack успешно установлена за {:.2} с!",
                    started.elapsed().as_secs_f64()
                );
                println!("  Название:         {}", outcome.index.name);
                println!("  Версия сборки:    {}", outcome.index.version_id);
                println!("  Версия Minecraft: {}", outcome.minecraft_version);
                println!("  Файлов загружено: {}", outcome.installed_files.len());
                println!("  Распаковано overrides: {}", outcome.overrides_extracted);
                println!("--------------------------------------------------------------------------------");
                (
                    outcome.minecraft_version,
                    outcome.loader,
                    outcome.loader_version,
                )
            } else {
                let outcome = install_curseforge_modpack(
                    &pack_path,
                    &inst_dir,
                    &paths,
                    &net,
                    cf_client.as_ref(),
                    &pool,
                    &cancel.snapshot(),
                )
                .await?;

                println!("--------------------------------------------------------------------------------");
                println!(
                    "[MQ] Сборка CurseForge .zip успешно установлена за {:.2} с!",
                    started.elapsed().as_secs_f64()
                );
                println!(
                    "  Файлов установлено: {}",
                    outcome.installed_files.len() + outcome.overrides_extracted
                );
                println!("--------------------------------------------------------------------------------");
                (
                    outcome.minecraft_version,
                    outcome.loader,
                    outcome.loader_version,
                )
            };

            let mut manifest = InstanceManifest::new(trimmed_name, &mc_ver, ldr, ldr_ver.clone());
            manifest.id = slug;
            manifest.memory_min_mb = config.default_memory_min_mb;
            manifest.memory_max_mb = config.default_memory_max_mb;
            manifest.jvm_args = config.default_jvm_args.clone();
            manifest.wrapper_cmd = config.default_wrapper.clone();
            manifest.save_to_dir(&inst_dir)?;

            let cas = CasStore::new(paths.clone());
            let req = InstallRequest {
                mc_version: mc_ver.clone(),
                loader: ldr,
                loader_version: ldr_ver,
                instance_dir: inst_dir.clone(),
                mock_base_url: resolve_mojang_mock_base_url(&paths),
            };
            println!("[MQ] Установка Minecraft {} ({:?})...", mc_ver, ldr);
            let _ = install_game(
                &req,
                &paths,
                &net,
                &cas,
                &pool,
                &cancel.snapshot(),
                Some(&bus),
            )
            .await?;
        }
    }
    Ok(())
}

fn parse_loader(s: &str) -> Result<ModLoaderKind> {
    match s.to_lowercase().as_str() {
        "vanilla" => Ok(ModLoaderKind::Vanilla),
        "fabric" => Ok(ModLoaderKind::Fabric),
        "quilt" => Ok(ModLoaderKind::Quilt),
        "forge" => Ok(ModLoaderKind::Forge),
        "neoforge" => Ok(ModLoaderKind::NeoForge),
        _ => bail!(
            "Неизвестный загрузчик модов '{}'. Доступные: vanilla, fabric, quilt, forge, neoforge",
            s
        ),
    }
}

async fn cmd_instances(args: InstancesArgs, paths: MqPaths) -> Result<()> {
    let mgr = InstanceManager::new(paths.clone());
    match args.action {
        InstancesSubcommand::List => {
            let instances = mgr.list_instances()?;
            if instances.is_empty() {
                println!("Инстансы не найдены. Создайте инстанс: mq instances create <name> --version <version>");
                return Ok(());
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
            println!(
                "{:<24} {:<10} {:<14} {:<12} ИМЯ",
                "ID", "ВЕРСИЯ", "МОДЛОАДЕР", "ВРЕМЯ"
            );
            println!(
                "--------------------------------------------------------------------------------"
            );
            for inst in instances {
                let loader_str = match inst.loader {
                    ModLoaderKind::Vanilla => "Vanilla".to_string(),
                    ModLoaderKind::Fabric => {
                        format!("Fabric {}", inst.loader_version.as_deref().unwrap_or(""))
                    }
                    ModLoaderKind::Quilt => {
                        format!("Quilt {}", inst.loader_version.as_deref().unwrap_or(""))
                    }
                    ModLoaderKind::Forge => {
                        format!("Forge {}", inst.loader_version.as_deref().unwrap_or(""))
                    }
                    ModLoaderKind::NeoForge => {
                        format!("NeoForge {}", inst.loader_version.as_deref().unwrap_or(""))
                    }
                };
                let hours = inst.playtime_secs / 3600;
                let mins = (inst.playtime_secs % 3600) / 60;
                let time_str = format!("{}ч {}м", hours, mins);
                println!(
                    "{:<24} {:<10} {:<14} {:<12} {}",
                    inst.id.as_str(),
                    inst.mc_version,
                    loader_str,
                    time_str,
                    inst.name
                );
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        InstancesSubcommand::Create {
            name,
            version,
            loader,
            loader_version,
        } => {
            let ldr = parse_loader(&loader)?;
            let created = mgr.create_instance(&name, &version, ldr, loader_version)?;
            println!(
                "[MQ] Инстанс '{}' успешно создан (ID: {})",
                created.name,
                created.id.as_str()
            );
        }
        InstancesSubcommand::Delete { instance, force: _ } => {
            mgr.delete_instance(&instance)?;
            println!("[MQ] Инстанс '{}' успешно удалён", instance);
        }
        InstancesSubcommand::Clone { instance, new_name } => {
            let cloned = mgr.clone_instance(&instance, &new_name)?;
            println!(
                "[MQ] Инстанс '{}' клонирован в '{}' (ID: {})",
                instance,
                cloned.name,
                cloned.id.as_str()
            );
        }
        InstancesSubcommand::Export { instance, out } => {
            let inst = mgr.load_instance(&instance)?;
            let inst_dir = paths.instance_dir(inst.id.as_str());
            mq_instances::export_instance_to_zip(&inst_dir, &out)?;
            println!(
                "[MQ] Инстанс '{}' экспортирован в {}",
                inst.name,
                out.display()
            );
        }
        InstancesSubcommand::Import { file, name } => {
            let imported = mq_instances::import_instance_from_zip(
                &file,
                &paths.instances_dir(),
                name.as_deref(),
            )?;
            println!(
                "[MQ] Инстанс '{}' успешно импортирован (ID: {})",
                imported.name,
                imported.id.as_str()
            );
        }
    }
    Ok(())
}

async fn cmd_java(args: JavaArgs, paths: MqPaths) -> Result<()> {
    match args.action {
        JavaSubcommand::List => {
            let runtimes = discover_java_runtimes_with_extra(Some(&paths.java_dir()));
            if runtimes.is_empty() {
                println!("Java не обнаружена в системе.");
                println!("Установите JRE автоматически: mq java download --version 21");
                return Ok(());
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
            println!("{:<8} {:<10} {:<24} ПУТЬ", "MAJOR", "ВЕРСИЯ", "ПОСТАВЩИК");
            println!(
                "--------------------------------------------------------------------------------"
            );
            for rt in runtimes {
                println!(
                    "{:<8} {:<10} {:<24} {}",
                    rt.major_version,
                    rt.full_version,
                    rt.vendor,
                    rt.path.display()
                );
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        JavaSubcommand::Download { version } => {
            if version != 8 && version != 17 && version != 21 {
                bail!(
                    "Поддерживаются только версии 8, 17 или 21 (указана: {})",
                    version
                );
            }
            println!("[MQ] Загрузка Adoptium Temurin JRE {}...", version);
            let java_dir = paths.java_dir();
            let http_client = reqwest::Client::new();
            let installed =
                mq_launch::download_adoptium_java(&http_client, version, &java_dir).await?;
            println!(
                "\n[MQ] JRE {} успешно установлена в: {}",
                version,
                installed.home_dir.display()
            );
        }
    }
    Ok(())
}

async fn cmd_accounts(args: AccountsArgs, paths: MqPaths) -> Result<()> {
    let mut store = AccountStore::load_or_default(&paths)?;
    match args.action {
        AccountsSubcommand::List => {
            let accounts = store.list_accounts();
            if accounts.is_empty() {
                println!("Аккаунты не найдены. Добавьте оффлайн-профиль: mq accounts add --username <имя>");
                return Ok(());
            }
            let active_id = store.active_account().map(|a| a.id.to_string());
            println!(
                "--------------------------------------------------------------------------------"
            );
            println!("{:<3} {:<20} {:<12} UUID", "АКТ", "ИМЯ", "ТИП");
            println!(
                "--------------------------------------------------------------------------------"
            );
            for a in accounts {
                let is_active = if active_id.as_deref() == Some(&a.id.to_string()) {
                    "*"
                } else {
                    " "
                };
                let kind_str = match a.kind {
                    AccountKind::Offline => "Offline",
                    AccountKind::ElyBy => "Ely.by",
                    AccountKind::Microsoft => "Microsoft",
                };
                println!(
                    "{:<3} {:<20} {:<12} {}",
                    is_active, a.username, kind_str, a.uuid
                );
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        AccountsSubcommand::Add {
            username,
            offline: _,
            ely,
        } => {
            if ely {
                let oauth_cfg = mq_auth::ElyByOAuthConfig::default();
                let client_id = match oauth_cfg.client_id {
                    Some(id) if !id.trim().is_empty() => id,
                    _ => {
                        println!("[MQ] Для входа через браузер требуется Client ID приложения Ely.by OAuth2.");
                        println!("1. Зарегистрируйте приложение на https://account.ely.by/dev/applications");
                        println!("2. Укажите Redirect URI: http://127.0.0.1:25585/callback");
                        println!(
                            "3. Задайте переменную окружения MQ_ELYBY_CLIENT_ID=<ваш_client_id>"
                        );
                        bail!("Не настроен MQ_ELYBY_CLIENT_ID");
                    }
                };

                let state_str = uuid::Uuid::new_v4().to_string();
                let pkce = mq_auth::PkcePair::generate();
                let srv =
                    mq_auth::ElyByOAuthFlow::bind_loopback_server(oauth_cfg.redirect_port).await?;
                let actual_port = srv.port;
                let auth_url = mq_auth::ElyByOAuthFlow::generate_auth_url_pkce(
                    &client_id,
                    actual_port,
                    &state_str,
                    &pkce.challenge,
                );
                println!("[MQ] Откройте следующую ссылку в браузере для авторизации:");
                println!("     {auth_url}");
                let _ = mq_core::platform::open_url(&auth_url);
                println!("[MQ] Ожидание завершения авторизации в браузере (порт {actual_port})...");

                let code =
                    mq_auth::ElyByOAuthFlow::wait_for_callback(srv, &state_str, None).await?;
                let http = reqwest::Client::new();
                let redirect_uri = format!("http://127.0.0.1:{actual_port}/callback");
                let token_resp = mq_auth::ElyByOAuthFlow::exchange_code_pkce(
                    &http,
                    &client_id,
                    &code,
                    Some(&pkce.verifier),
                    &redirect_uri,
                    oauth_cfg.client_secret.as_deref(),
                )
                .await?;
                let info =
                    mq_auth::ElyByOAuthFlow::fetch_account_info(&http, &token_resp.access_token)
                        .await?;

                let acc = mq_auth::AccountProfile {
                    id: mq_core::AccountId::new_v4(),
                    username: info.username.clone(),
                    uuid: uuid::Uuid::parse_str(&info.uuid)
                        .unwrap_or_else(|_| uuid::Uuid::new_v4()),
                    kind: mq_auth::AccountKind::ElyBy,
                    access_token: mq_core::SecretString::new(token_resp.access_token),
                    refresh_token: token_resp.refresh_token.map(mq_core::SecretString::new),
                    client_token: None,
                    expires_at: token_resp
                        .expires_in
                        .map(|secs| chrono::Utc::now() + chrono::Duration::seconds(secs as i64)),
                    skin_url: None,
                    avatar_head: None,
                };
                store.upsert_account(acc, true);
                store.save(&paths)?;
                println!(
                    "[MQ] Успешный вход через Ely.by: {} (UUID: {})!",
                    info.username, info.uuid
                );
            } else {
                let uname = username.ok_or_else(|| {
                    anyhow::anyhow!("Укажите никнейм: mq accounts add --username <ник>")
                })?;
                let acc = create_offline_account(&uname)?;
                store.upsert_account(acc.clone(), true);
                store.save(&paths)?;
                println!(
                    "[MQ] Оффлайн-профиль '{}' создан и выбран активным",
                    acc.username
                );
            }
        }
        AccountsSubcommand::Switch { id } => {
            store.select_account(&id)?;
            store.save(&paths)?;
            println!("[MQ] Активный аккаунт переключён на: {}", id);
        }
        AccountsSubcommand::Remove { id } => {
            let removed = store.remove_account(&id);
            if removed {
                store.save(&paths)?;
                println!("[MQ] Аккаунт '{}' удалён", id);
            } else {
                bail!("Не удалось найти или удалить аккаунт '{}'", id);
            }
        }
    }
    Ok(())
}

async fn cmd_worlds(args: WorldsArgs, paths: MqPaths) -> Result<()> {
    let mgr = InstanceManager::new(paths.clone());
    match args.action {
        WorldsSubcommand::List { instance } => {
            let inst = mgr.load_instance(&instance)?;
            let instance_dir = paths.instance_dir(inst.id.as_str());
            let worlds = mq_instances::list_worlds(&instance_dir)?;
            if worlds.is_empty() {
                println!("Миры в инстансе '{}' не найдены.", inst.name);
                return Ok(());
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
            println!(
                "{:<24} {:<20} {:<12} ПОСЛЕДНЯЯ ИГРА",
                "ПАПКА", "НАЗВАНИЕ", "РЕЖИМ"
            );
            println!(
                "--------------------------------------------------------------------------------"
            );
            for w in worlds {
                let last_str = w
                    .last_played
                    .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                    .unwrap_or_else(|| "Никогда".to_string());
                println!(
                    "{:<24} {:<20} {:<12} {}",
                    w.folder_name, w.display_name, w.game_mode, last_str
                );
            }
            println!(
                "--------------------------------------------------------------------------------"
            );
        }
        WorldsSubcommand::Backup {
            instance,
            world,
            out,
        } => {
            let inst = mgr.load_instance(&instance)?;
            let inst_dir = paths.instance_dir(inst.id.as_str());
            let backup_path = if let Some(out_path) = out {
                mq_instances::export_world_to_zip(&inst_dir, &world, &out_path)?;
                out_path
            } else {
                mq_instances::backup_world(
                    &inst_dir,
                    &paths.backups_dir(),
                    inst.id.as_str(),
                    &world,
                )?
            };
            println!(
                "[MQ] Резервная копия сохранена в: {}",
                backup_path.display()
            );
        }
        WorldsSubcommand::Restore { instance, backup } => {
            let inst = mgr.load_instance(&instance)?;
            let inst_dir = paths.instance_dir(inst.id.as_str());
            let inst_backup_dir = paths.backups_dir().join(inst.id.as_str());
            std::fs::create_dir_all(&inst_backup_dir)?;

            let (file_name, cleanup_file) = if backup.is_file() {
                let name = backup
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("world_restore.zip");
                let staged =
                    inst_backup_dir.join(format!(".staged-{}-{}", uuid::Uuid::new_v4(), name));
                std::fs::copy(&backup, &staged)?;
                let staged_name = staged.file_name().unwrap().to_str().unwrap().to_string();
                (staged_name, Some(staged))
            } else {
                let name = backup
                    .file_name()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| anyhow::anyhow!("Неверный путь к файлу резервной копии"))?
                    .to_string();
                (name, None)
            };

            let restore_res = mq_instances::restore_world(
                &paths.backups_dir(),
                inst.id.as_str(),
                &file_name,
                &inst_dir,
                None,
            );
            if let Some(to_clean) = cleanup_file {
                let _ = std::fs::remove_file(to_clean);
            }
            let restored = restore_res?;
            println!("[MQ] Мир успешно восстановлен в: {}", restored.display());
        }
    }
    Ok(())
}

fn detect_os_pretty_name() -> String {
    #[cfg(target_os = "linux")]
    if let Some(pretty) = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|c| {
            c.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| {
                l.trim_start_matches("PRETTY_NAME=")
                    .trim_matches('"')
                    .to_string()
            })
        })
        .filter(|s| !s.is_empty())
    {
        return pretty;
    }

    sysinfo::System::long_os_version()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| sysinfo::System::name().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| {
            if cfg!(target_os = "windows") {
                "Windows".to_string()
            } else {
                std::env::consts::OS.to_string()
            }
        })
}

fn detect_cpu_model() -> String {
    #[cfg(target_os = "linux")]
    if let Some(model) = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|c| {
            c.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty())
    {
        return model;
    }

    let sys = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::nothing().with_cpu(sysinfo::CpuRefreshKind::nothing()),
    );
    sys.cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown CPU".to_string())
}

#[cfg(unix)]
fn detect_free_disk_bytes(path: &std::path::Path) -> Option<u64> {
    rustix::fs::statvfs(path)
        .ok()
        .map(|s| s.f_bavail * s.f_frsize)
}

#[cfg(target_os = "windows")]
fn detect_free_disk_bytes(path: &std::path::Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;

    extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_avail: u64 = 0;
    let mut total_bytes: u64 = 0;
    let mut total_free: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free_avail,
            &mut total_bytes,
            &mut total_free,
        )
    };
    if ok != 0 {
        Some(free_avail)
    } else {
        None
    }
}

#[cfg(not(any(unix, target_os = "windows")))]
fn detect_free_disk_bytes(_path: &std::path::Path) -> Option<u64> {
    None
}

async fn cmd_doctor(args: DoctorArgs, paths: MqPaths) -> Result<()> {
    if let Some(ref version) = args.install {
        return cmd_doctor_install(version, &args, &paths).await;
    }

    if !args.json {
        println!(
            "================================================================================"
        );
        println!(
            "                   MQ LAUNCHER v{} — СИСТЕМНЫЙ ДИАГНОСТ (DOCTOR)",
            env!("CARGO_PKG_VERSION")
        );
        println!(
            "================================================================================"
        );
    }

    // 1. OS & Architecture
    let os_name = detect_os_pretty_name();
    let arch = std::env::consts::ARCH;
    if !args.json {
        println!("[СИСТЕМА]   ОС: {} | Архитектура: {}", os_name, arch);
    }

    // 2. CPU
    let num_cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);
    let cpu_model = detect_cpu_model();
    if !args.json {
        println!(
            "[ПРОЦЕССОР] Модель: {} (Логических ядер: {})",
            cpu_model, num_cpus
        );
    }

    // 3. GPU & Drivers via wgpu
    let instance = wgpu::Instance::default();
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
        })
        .await;
    if !args.json {
        match adapter {
            Some(ref a) => {
                let info = a.get_info();
                println!(
                    "[ГРАФИКА]   Устройство: {} (Поставщик: 0x{:04x}, Бэкенд: {:?}, Драйвер: {})",
                    info.name, info.vendor, info.backend, info.driver
                );
            }
            None => {
                println!(
                    "[ГРАФИКА]   Предупреждение: Аппаратный адаптер Vulkan/DX12/OpenGL не обнаружен."
                );
            }
        }
    }

    // 4. Java Runtimes
    let runtimes = discover_java_runtimes_with_extra(Some(&paths.java_dir()));
    if !args.json {
        println!("[JAVA]      Обнаружено сред исполнения: {}", runtimes.len());
        for rt in &runtimes {
            println!(
                "            * Java {:<2} ({} - {}) -> {}",
                rt.major_version,
                rt.full_version,
                rt.vendor,
                rt.path.display()
            );
        }
        if runtimes.is_empty() {
            println!("            [!] Рекомендуется загрузить JRE: mq java download --version 21");
        }

        // 5. Network Connectivity Checks
        println!("[СЕТЬ]      Проверка доступности игровых сервисов:");
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .build()
        .unwrap_or_default();

    let cf_api_key = AppConfig::load_or_default(&paths)
        .ok()
        .and_then(|c| c.effective_cf_api_key());

    let mojang_url = if let Some(ref mock) = args.mock_base_url {
        format!(
            "{}/mc/game/version_manifest_v2.json",
            mock.trim_end_matches('/')
        )
    } else if let Some(ref mock) = resolve_mojang_mock_base_url(&paths) {
        format!(
            "{}/mc/game/version_manifest_v2.json",
            mock.trim_end_matches('/')
        )
    } else {
        "https://launchermeta.mojang.com/mc/game/version_manifest_v2.json".to_string()
    };

    let endpoints = [
        ("Mojang Manifest", mojang_url.as_str()),
        (
            "Modrinth API",
            "https://api.modrinth.com/v2/search?query=fabric-api",
        ),
        (
            "CurseForge API",
            "https://api.curseforge.com/v1/categories?gameId=432",
        ),
    ];

    let mut net_results = Vec::new();
    for (name, url) in endpoints {
        let start = Instant::now();
        let mut req = client.get(url);
        if name == "CurseForge API" {
            if let Some(ref key) = cf_api_key {
                req = req.header("x-api-key", key);
            }
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let ms = start.elapsed().as_millis();
                if !args.json {
                    println!("            * {:<18} [{}] - {} мс", name, status, ms);
                }
                net_results.push((name.to_string(), status.as_u16(), ms, None));
            }
            Err(e) => {
                if !args.json {
                    println!("            * {:<18} [НЕДОСТУПЕН: {}]", name, e);
                }
                net_results.push((name.to_string(), 0, 0, Some(e.to_string())));
            }
        }
    }

    // 6. Storage & Disk Space
    let data_dir = &paths.data_dir;
    let free_space = detect_free_disk_bytes(data_dir);

    if args.json {
        let report = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "system": {
                "os": os_name,
                "arch": arch,
            },
            "cpu": {
                "model": cpu_model,
                "logical_cores": num_cpus,
            },
            "gpu": adapter.as_ref().map(|a| {
                let info = a.get_info();
                serde_json::json!({
                    "name": info.name,
                    "vendor": format!("0x{:04x}", info.vendor),
                    "backend": format!("{:?}", info.backend),
                    "driver": info.driver,
                })
            }),
            "java_runtimes_count": runtimes.len(),
            "network": net_results.into_iter().map(|(n, s, ms, err)| {
                serde_json::json!({
                    "endpoint": n,
                    "status_code": s,
                    "latency_ms": ms,
                    "error": err,
                })
            }).collect::<Vec<_>>(),
            "storage": {
                "data_dir": data_dir.display().to_string(),
                "free_bytes": free_space,
            }
        });
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }

    println!("[ДИСК]      Каталог данных: {}", data_dir.display());
    if let Some(free) = free_space {
        println!(
            "            Свободно на диске: {:.2} GiB",
            free as f64 / (1024.0 * 1024.0 * 1024.0)
        );
    }
    let version = env!("CARGO_PKG_VERSION");
    println!("================================================================================");
    println!("[MQ DOCTOR] Все ключевые подсистемы MQ v{version} проанализированы.");
    println!("================================================================================");

    if args.export {
        let export_text = format!(
            "### MQ Launcher v{version} — Системная диагностика\n- ОС: {os_name}\n- Архитектура: {arch}\n- Процессор: {cpu_model} ({num_cpus} ядер)\n- Среды Java: {} шт.\n- Каталог данных: {}\n",
            runtimes.len(),
            data_dir.display()
        );
        println!("\n--- [ЭКСПОРТ ДИАГНОСТИКИ (САНИТИЗИРОВАН)] ---");
        println!("{}", doctor::sanitize_diagnostics(&export_text, &[]));
    }

    Ok(())
}

async fn build_snapshot_app(
    screen: &str,
    is_demo: bool,
    paths: &MqPaths,
    threads: Option<usize>,
) -> Result<(mq_ui::MqApp, Option<tempfile::TempDir>)> {
    let num_t = threads.unwrap_or_else(default_cpu_threads);
    let pool = Arc::new(ComputePool::new(num_t));

    if is_demo {
        let temp_dir = tempfile::tempdir().context("Failed to create demo temp dir")?;
        let demo_root = temp_dir.path().to_path_buf();
        let demo_paths = MqPaths::with_root(&demo_root);
        std::fs::create_dir_all(demo_paths.instances_dir())?;
        std::fs::create_dir_all(&demo_paths.data_dir)?;
        std::fs::create_dir_all(&demo_paths.config_dir)?;

        let mut config = AppConfig::default();
        match screen {
            "settings-light" | "07-settings-light" => {
                config.theme.apply_preset(ThemePreset::LightClean);
            }
            "instances-glass" | "settings-glass" | "settings-glass-split" => {
                config.theme.apply_preset(ThemePreset::LiquidGlass);
                config.theme.liquid_glass.backdrop = mq_core::LiquidGlassBackdrop::Silk;
            }
            "settings-glass-grid" => {
                config.theme.apply_preset(ThemePreset::LiquidGlass);
                config.theme.liquid_glass.backdrop = mq_core::LiquidGlassBackdrop::Grid;
            }
            "instances-glass-map" => {
                config.theme.apply_preset(ThemePreset::LiquidGlass);
                config.theme.liquid_glass.backdrop = mq_core::LiquidGlassBackdrop::Map;
            }
            "instances-glass-ember" => {
                config.theme.apply_preset(ThemePreset::LiquidGlass);
                config.theme.liquid_glass.backdrop = mq_core::LiquidGlassBackdrop::Ember;
            }
            _ => {
                config.theme.apply_preset(ThemePreset::MatteDark);
            }
        }

        let mut state = UiState::new(demo_paths.clone(), config, pool)
            .context("Failed to initialize UI state for demo")?;

        // 1. Instances: Vanilla 1.21.4, Fabric Optimization, NeoForge Adventures
        let inst1_dir = demo_paths.instance_dir("vanilla-1-21-4");
        std::fs::create_dir_all(&inst1_dir)?;
        let mut m1 =
            InstanceManifest::new("Vanilla 1.21.4", "1.21.4", ModLoaderKind::Vanilla, None);
        m1.id = InstanceId::new("vanilla-1-21-4")?;
        m1.playtime_secs = 18_420;
        m1.last_played = Some(chrono::Utc::now() - chrono::Duration::hours(2));
        m1.save_to_dir(&inst1_dir)?;
        let st1 = serde_json::json!({
            "schema_version": 1,
            "instance_id": "vanilla-1-21-4",
            "mc_version": "1.21.4",
            "loader": "vanilla",
            "status": "ready",
            "installed_at": "2026-11-01T12:00:00Z",
            "libraries_count": 64,
            "assets_count": 1280,
            "natives_count": 8
        });
        std::fs::write(
            inst1_dir.join("install_state.json"),
            serde_json::to_string_pretty(&st1)?,
        )?;

        let inst2_dir = demo_paths.instance_dir("fabric-optimization");
        std::fs::create_dir_all(&inst2_dir)?;
        let mut m2 = InstanceManifest::new(
            "Fabric Optimization",
            "1.21.1",
            ModLoaderKind::Fabric,
            Some("0.16.9".to_string()),
        );
        m2.id = InstanceId::new("fabric-optimization")?;
        m2.playtime_secs = 84_150;
        m2.last_played = Some(chrono::Utc::now() - chrono::Duration::hours(1));
        m2.save_to_dir(&inst2_dir)?;
        let st2 = serde_json::json!({
            "schema_version": 1,
            "instance_id": "fabric-optimization",
            "mc_version": "1.21.1",
            "loader": "fabric",
            "loader_version": "0.16.9",
            "status": "ready",
            "installed_at": "2026-11-02T15:30:00Z",
            "libraries_count": 82,
            "assets_count": 1340,
            "natives_count": 8
        });
        std::fs::write(
            inst2_dir.join("install_state.json"),
            serde_json::to_string_pretty(&st2)?,
        )?;

        let shaders_dir = inst2_dir.join("shaderpacks");
        std::fs::create_dir_all(&shaders_dir)?;
        std::fs::write(
            shaders_dir.join("ComplementaryReimagined_r5.2.2.zip"),
            vec![0u8; 3_452_190],
        )?;
        std::fs::write(shaders_dir.join("BSL_v8.2.09.zip"), vec![0u8; 2_150_840])?;
        std::fs::write(
            shaders_dir.join("Solas_Shader_V2.1.zip"),
            vec![0u8; 1_842_300],
        )?;
        std::fs::write(
            shaders_dir.join("Make_Up_Ultra_Fast_v8.8.zip.disabled"),
            vec![0u8; 1_280_450],
        )?;

        let inst3_dir = demo_paths.instance_dir("neoforge-adventures");
        std::fs::create_dir_all(&inst3_dir)?;
        let mut m3 = InstanceManifest::new(
            "NeoForge Adventures",
            "1.21.1",
            ModLoaderKind::NeoForge,
            Some("21.1.65".to_string()),
        );
        m3.id = InstanceId::new("neoforge-adventures")?;
        m3.playtime_secs = 42_600;
        m3.last_played = Some(chrono::Utc::now() - chrono::Duration::days(1));
        m3.save_to_dir(&inst3_dir)?;
        let st3 = serde_json::json!({
            "schema_version": 1,
            "instance_id": "neoforge-adventures",
            "mc_version": "1.21.1",
            "loader": "neoforge",
            "loader_version": "21.1.65",
            "status": "ready",
            "installed_at": "2026-11-03T18:00:00Z",
            "libraries_count": 115,
            "assets_count": 1340,
            "natives_count": 8
        });
        std::fs::write(
            inst3_dir.join("install_state.json"),
            serde_json::to_string_pretty(&st3)?,
        )?;

        state.instances = vec![m1, m2, m3];
        state.selected_instance_id = Some(InstanceId::new("fabric-optimization")?);

        // 2. Offline account "Player"
        let offline_profile = mq_auth::create_offline_account("Player")?;
        state.accounts.upsert_account(offline_profile, true);

        // 3. Mods installed for fabric-optimization
        state.installed_mods = vec![
            InstalledModEntry {
                file_name: "sodium-fabric-0.5.11+mc1.21.1.jar".into(),
                path: PathBuf::from("mods/sodium-fabric-0.5.11+mc1.21.1.jar"),
                enabled: true,
                mod_id: "sodium".into(),
                name: "Sodium".into(),
                version: "0.5.11+mc1.21.1".into(),
                authors: vec!["JellySquid".into(), "IMS".into()],
                description: Some("Современный движок рендеринга для Minecraft, кардинально повышающий FPS и плавность кадров.".into()),
                loader: Some(ModLoaderKind::Fabric),
                dependencies: vec!["fabricloader".into()],
                sha1: Sha1Digest::from_bytes([0u8; 20]),
                sha512: Sha512Digest::from_bytes([0u8; 64]),
                size: 1_420_180,
            },
            InstalledModEntry {
                file_name: "lithium-fabric-0.12.7+mc1.21.1.jar".into(),
                path: PathBuf::from("mods/lithium-fabric-0.12.7+mc1.21.1.jar"),
                enabled: true,
                mod_id: "lithium".into(),
                name: "Lithium".into(),
                version: "0.12.7+mc1.21.1".into(),
                authors: vec!["JellySquid".into()],
                description: Some("Оптимизация физики, искусственного интеллекта мобов и загрузки чанков без изменения механик игры.".into()),
                loader: Some(ModLoaderKind::Fabric),
                dependencies: vec!["fabricloader".into()],
                sha1: Sha1Digest::from_bytes([0u8; 20]),
                sha512: Sha512Digest::from_bytes([0u8; 64]),
                size: 680_400,
            },
            InstalledModEntry {
                file_name: "iris-fabric-1.7.3+mc1.21.1.jar".into(),
                path: PathBuf::from("mods/iris-fabric-1.7.3+mc1.21.1.jar"),
                enabled: true,
                mod_id: "iris".into(),
                name: "Iris Shaders".into(),
                version: "1.7.3+mc1.21.1".into(),
                authors: vec!["coderbot".into(), "Iris Team".into()],
                description: Some("Современный высокопроизводительный движок шейдеров с полной поддержкой ShadersMod/OptiFine наборов.".into()),
                loader: Some(ModLoaderKind::Fabric),
                dependencies: vec!["sodium".into(), "fabricloader".into()],
                sha1: Sha1Digest::from_bytes([0u8; 20]),
                sha512: Sha512Digest::from_bytes([0u8; 64]),
                size: 2_890_120,
            },
            InstalledModEntry {
                file_name: "fabric-api-0.102.0+1.21.1.jar".into(),
                path: PathBuf::from("mods/fabric-api-0.102.0+1.21.1.jar"),
                enabled: true,
                mod_id: "fabric-api".into(),
                name: "Fabric API".into(),
                version: "0.102.0+1.21.1".into(),
                authors: vec!["FabricMC".into()],
                description: Some("Базовые хуки и системные библиотеки для экосистемы модов Fabric.".into()),
                loader: Some(ModLoaderKind::Fabric),
                dependencies: vec!["fabricloader".into()],
                sha1: Sha1Digest::from_bytes([0u8; 20]),
                sha512: Sha512Digest::from_bytes([0u8; 64]),
                size: 2_150_000,
            },
            InstalledModEntry {
                file_name: "ferritecore-7.0.0-fabric.jar".into(),
                path: PathBuf::from("mods/ferritecore-7.0.0-fabric.jar"),
                enabled: true,
                mod_id: "ferritecore".into(),
                name: "FerriteCore".into(),
                version: "7.0.0".into(),
                authors: vec!["malte0811".into()],
                description: Some("Оптимизация потребления оперативной памяти Minecraft структурами данных.".into()),
                loader: Some(ModLoaderKind::Fabric),
                dependencies: vec!["fabricloader".into()],
                sha1: Sha1Digest::from_bytes([0u8; 20]),
                sha512: Sha512Digest::from_bytes([0u8; 64]),
                size: 340_200,
            },
        ];

        // 4. Modrinth catalog hits
        state.catalog.source = mq_mods::CatalogSourceFilter::Modrinth;
        state.catalog.query = "optimization".to_string();
        state.catalog.searched = true;
        state.catalog.hits = vec![
            CatalogHit {
                source: mq_mods::CatalogSource::Modrinth,
                project_id: "AANobbMI".into(),
                slug: "sodium".into(),
                title: "Sodium".into(),
                description: "Современный движок рендеринга для Minecraft, кардинально повышающий FPS.".into(),
                author: "JellySquid".into(),
                downloads: 34_820_000,
                icon_url: None,
                project_kind: mq_mods::ProjectKind::Mod,
                loaders: vec!["fabric".into(), "quilt".into()],
                game_versions: vec!["1.21.1".into(), "1.21".into(), "1.20.6".into()],
                latest_version: Some("0.5.11+mc1.21.1".into()),
            },
            CatalogHit {
                source: mq_mods::CatalogSource::Modrinth,
                project_id: "YL57xq9U".into(),
                slug: "iris".into(),
                title: "Iris Shaders".into(),
                description: "Современный движок шейдеров для Minecraft с высокой производительностью и совместимостью.".into(),
                author: "Iris Team".into(),
                downloads: 27_450_000,
                icon_url: None,
                project_kind: mq_mods::ProjectKind::Mod,
                loaders: vec!["fabric".into(), "quilt".into()],
                game_versions: vec!["1.21.1".into(), "1.21".into()],
                latest_version: Some("1.7.3+mc1.21.1".into()),
            },
            CatalogHit {
                source: mq_mods::CatalogSource::Modrinth,
                project_id: "gvQqBUqZ".into(),
                slug: "lithium".into(),
                title: "Lithium".into(),
                description: "Оптимизация серверной и клиентской физики, тиков и загрузки чанков.".into(),
                author: "JellySquid".into(),
                downloads: 22_100_000,
                icon_url: None,
                project_kind: mq_mods::ProjectKind::Mod,
                loaders: vec!["fabric".into(), "quilt".into(), "neoforge".into()],
                game_versions: vec!["1.21.1".into(), "1.21".into()],
                latest_version: Some("0.12.7+mc1.21.1".into()),
            },
            CatalogHit {
                source: mq_mods::CatalogSource::Modrinth,
                project_id: "uXXizFIs".into(),
                slug: "ferrite-core".into(),
                title: "FerriteCore".into(),
                description: "Снижение потребления оперативной памяти (RAM) Minecraft структурами данных.".into(),
                author: "malte0811".into(),
                downloads: 18_900_000,
                icon_url: None,
                project_kind: mq_mods::ProjectKind::Mod,
                loaders: vec!["fabric".into(), "forge".into(), "neoforge".into()],
                game_versions: vec!["1.21.1".into(), "1.21".into()],
                latest_version: Some("7.0.0".into()),
            },
            CatalogHit {
                source: mq_mods::CatalogSource::Modrinth,
                project_id: "1KVo5zza".into(),
                slug: "fabulously-optimized".into(),
                title: "Fabulously Optimized".into(),
                description: "Простая сборка, ориентированная на максимальную производительность и графику.".into(),
                author: "RobotPantheon".into(),
                downloads: 8_700_000,
                icon_url: None,
                project_kind: mq_mods::ProjectKind::Modpack,
                loaders: vec!["fabric".into()],
                game_versions: vec!["1.21.1".into()],
                latest_version: Some("5.9.1".into()),
            },
            CatalogHit {
                source: mq_mods::CatalogSource::Modrinth,
                project_id: "R2OftAxM".into(),
                slug: "complementary-reimagined".into(),
                title: "Complementary Reimagined".into(),
                description: "Исключительное визуальное качество, детализированное освещение и производительность.".into(),
                author: "EminGT".into(),
                downloads: 12_400_000,
                icon_url: None,
                project_kind: mq_mods::ProjectKind::Shader,
                loaders: vec!["iris".into(), "optifine".into()],
                game_versions: vec!["1.21.1".into(), "1.20.6".into()],
                latest_version: Some("r5.2.2".into()),
            },
        ];

        // 5. Clean neutral game logs
        let log_lines = [
            (GameLogLevel::Info, "Loading Minecraft 1.21.1 with Fabric Loader 0.16.9"),
            (GameLogLevel::Info, "Loading 5 mods: fabric-api 0.102.0+1.21.1, ferritecore 7.0.0, iris 1.7.3+mc1.21.1, lithium 0.12.7+mc1.21.1, sodium 0.5.11+mc1.21.1"),
            (GameLogLevel::Info, "SpongePowered MIXIN Subsystem Version 0.8.7"),
            (GameLogLevel::Info, "Setting user: Player"),
            (GameLogLevel::Info, "[Sodium] Hardware information: AMD Radeon Graphics (RADV) / Vulkan 1.3"),
            (GameLogLevel::Info, "[Iris] Found and initialized shaderpack: ComplementaryReimagined_r5.2.2.zip"),
            (GameLogLevel::Info, "Created: 2048x1024x4 minecraft:textures/atlas/blocks.png-atlas"),
            (GameLogLevel::Info, "Loaded 1420 block state definitions"),
            (GameLogLevel::Info, "Reloading ResourceManager: vanilla, fabric"),
            (GameLogLevel::Info, "OpenAL initialized: OpenAL Soft"),
            (GameLogLevel::Info, "Sound engine started"),
            (GameLogLevel::Info, "Minecraft client initialized successfully (Render FPS: 144)"),
        ];
        for (level, line) in log_lines {
            state.game_logs.push_back(GameLogEntry {
                instance: "fabric-optimization".into(),
                timestamp_ms: chrono::Utc::now().timestamp_millis(),
                level,
                line: line.into(),
            });
        }

        // 6. Neutral CPU telemetry
        state.latest_cpu = CpuSnapshot {
            total_pct: 4.2,
            per_core: vec![
                CoreCpuLoad {
                    core_id: 0,
                    usage_pct: 4.5,
                },
                CoreCpuLoad {
                    core_id: 1,
                    usage_pct: 3.8,
                },
                CoreCpuLoad {
                    core_id: 2,
                    usage_pct: 4.4,
                },
                CoreCpuLoad {
                    core_id: 3,
                    usage_pct: 4.1,
                },
            ],
            rss_mib: 142.0,
        };

        let tab = match screen {
            "instances" | "01-instances" | "grid" => mq_ui::NavTab::Instances,
            "instances-glass" | "instances-glass-map" | "instances-glass-ember" => {
                mq_ui::NavTab::Instances
            }
            "detail-mods" | "02-detail-mods" | "mods" | "detail" => mq_ui::NavTab::Instances,
            "shaders" | "03-shaders" | "detail-shaders" => mq_ui::NavTab::Instances,
            "catalog" | "04-catalog" => mq_ui::NavTab::Catalog,
            s if s.starts_with("catalog-") => mq_ui::NavTab::Catalog,
            "settings-catalog" => mq_ui::NavTab::Settings,
            "accounts" | "05-accounts" => mq_ui::NavTab::Accounts,
            "settings-matte" | "06-settings-matte" | "settings" => mq_ui::NavTab::Settings,
            "settings-light" | "07-settings-light" => mq_ui::NavTab::Settings,
            "settings-glass" | "settings-glass-split" | "settings-glass-grid" => {
                mq_ui::NavTab::Settings
            }
            "downloads" => mq_ui::NavTab::Downloads,
            "perf" | "performance" => mq_ui::NavTab::Performance,
            _ => mq_ui::NavTab::Instances,
        };

        let mut instances_view = mq_ui::InstancesView::default();
        let mut accounts_view = mq_ui::AccountsView::default();
        let mut settings_view = mq_ui::SettingsView::default();

        match screen {
            "instances" | "01-instances" | "grid" => {
                instances_view.view_mode = mq_ui::InstanceViewMode::Grid;
            }
            "instances-glass" | "instances-glass-map" | "instances-glass-ember" => {
                instances_view.view_mode = mq_ui::InstanceViewMode::Grid;
            }
            "detail-mods" | "02-detail-mods" | "mods" | "detail" => {
                instances_view.view_mode = mq_ui::InstanceViewMode::List;
                instances_view.current_tab = mq_ui::InstanceDetailTab::Mods;
            }
            "shaders" | "03-shaders" | "detail-shaders" => {
                instances_view.view_mode = mq_ui::InstanceViewMode::List;
                instances_view.current_tab = mq_ui::InstanceDetailTab::ShaderPacks;
            }
            "accounts" | "05-accounts" => {
                accounts_view.offline_username = "Player".to_string();
            }
            "settings-matte" | "06-settings-matte" | "settings" => {
                settings_view.active_section = Some(mq_ui::SettingsSection::Customization);
            }
            "settings-light" | "07-settings-light" => {
                settings_view.active_section = Some(mq_ui::SettingsSection::Customization);
            }
            "settings-glass" | "settings-glass-grid" => {
                settings_view.active_section = Some(mq_ui::SettingsSection::Customization);
            }
            "settings-glass-split" => {
                settings_view.active_section = Some(mq_ui::SettingsSection::Customization);
                settings_view.glass_compare_mode = mq_ui::GlassCompareMode::Split;
                settings_view.glass_split_frac = 0.5;
            }
            "settings-catalog" => {
                settings_view.active_section = Some(mq_ui::SettingsSection::Catalog);
            }
            _ => {}
        }
        mq_ui::catalog_demo::apply_demo_scene(&mut state, screen);

        let app = mq_ui::MqApp {
            state,
            current_tab: tab,
            instances_view,
            catalog_view: mq_ui::CatalogView::default(),
            downloads_view: mq_ui::downloads_view::DownloadsView,
            accounts_view,
            perf_view: mq_ui::PerfView,
            settings_view,
            frame_crash_message: None,
            recovery_journal: None,
            discord_rpc: None,
            window_hidden_for_game: false,
        };

        Ok((app, Some(temp_dir)))
    } else {
        // Normal non-demo mode
        let config = AppConfig::load_or_default(paths)?;
        let mut state =
            UiState::new(paths.clone(), config, pool).context("Failed to initialize UI state")?;

        let mgr = InstanceManager::new(paths.clone());
        if let Ok(insts) = mgr.list_instances() {
            state.instances = insts;
        }

        let tab = match screen {
            "instances" => mq_ui::NavTab::Instances,
            "detail" => mq_ui::NavTab::Instances,
            "catalog" => mq_ui::NavTab::Catalog,
            "downloads" => mq_ui::NavTab::Downloads,
            "accounts" => mq_ui::NavTab::Accounts,
            "perf" | "performance" => mq_ui::NavTab::Performance,
            "settings" => mq_ui::NavTab::Settings,
            _ => mq_ui::NavTab::Instances,
        };

        let mut app = mq_ui::MqApp {
            state,
            current_tab: tab,
            instances_view: mq_ui::InstancesView::default(),
            catalog_view: mq_ui::CatalogView::default(),
            downloads_view: mq_ui::downloads_view::DownloadsView,
            accounts_view: mq_ui::AccountsView::default(),
            perf_view: mq_ui::PerfView,
            settings_view: mq_ui::SettingsView::default(),
            frame_crash_message: None,
            recovery_journal: None,
            discord_rpc: None,
            window_hidden_for_game: false,
        };

        if screen == "detail" {
            if let Some(first) = app.state.instances.first() {
                app.state.selected_instance_id = Some(first.id.clone());
            }
        }

        Ok((app, None))
    }
}

async fn cmd_ui_snapshot(
    args: UiSnapshotArgs,
    paths: MqPaths,
    threads: Option<usize>,
) -> Result<()> {
    let is_demo = args.demo
        || std::env::var("MQ_DEMO")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

    let screen_str = args.screen.to_lowercase();
    if screen_str == "all" {
        let screens = [
            ("01-instances", "01-instances.png"),
            ("02-detail-mods", "02-detail-mods.png"),
            ("03-shaders", "03-shaders.png"),
            ("04-catalog", "04-catalog.png"),
            ("05-accounts", "05-accounts.png"),
            ("06-settings-matte", "06-settings-matte.png"),
            ("07-settings-light", "07-settings-light.png"),
        ];

        let out_dir = if args.out.extension().is_some() {
            args.out
                .parent()
                .unwrap_or_else(|| std::path::Path::new("docs/assets/screenshots"))
        } else {
            args.out.as_path()
        };
        std::fs::create_dir_all(out_dir)?;

        for (scr, filename) in screens {
            let out_file = out_dir.join(filename);
            println!(
                "[MQ] Генерация снимка экрана '{}' -> {} ({}x{}, demo: {})...",
                scr,
                out_file.display(),
                args.width,
                args.height,
                is_demo
            );
            let (mut app, _guard) = build_snapshot_app(scr, is_demo, &paths, threads).await?;
            mq_ui::capture_app_snapshot(&mut app, args.width, args.height, &out_file).await?;
        }
        println!(
            "[MQ] Все 7 снимков успешно сгенерированы в {}",
            out_dir.display()
        );
    } else {
        println!(
            "[MQ] Генерация снимка экрана '{}' ({}x{}, demo: {})...",
            args.screen, args.width, args.height, is_demo
        );
        let (mut app, _guard) = build_snapshot_app(&screen_str, is_demo, &paths, threads).await?;
        mq_ui::capture_app_snapshot(&mut app, args.width, args.height, &args.out).await?;
        println!("[MQ] Снимок сохранён: {}", args.out.display());
    }
    Ok(())
}

/// Runs empirical multi-threading benchmark and prints Amdahl scaling table (Lesson E3).
async fn cmd_bench(args: BenchArgs) -> Result<()> {
    println!("================================================================================");
    println!("   MQ AUTONOMOUS MULTITHREADED BENCHMARK (Amdahl Law & Core Saturation)");
    println!("================================================================================");

    let num_cpus = default_cpu_threads();
    let thread_counts = match args.threads {
        Some(t) => vec![t.clamp(1, 256)],
        None => thread_ladder(num_cpus),
    };

    println!("[MQ BENCH] Доступно логических ядер CPU: {}", num_cpus);
    println!("[MQ BENCH] Сетка замеров потоков: {:?}", thread_counts);

    let mock_cfg = if args.quick {
        MockConfig {
            asset_count: 500,
            library_count: 30,
            modpack_mod_count: 40,
            fail_first_n_requests: 0,
        }
    } else {
        MockConfig::default() // 3200 assets, 110 libs, 220 modpack mods
    };

    println!("[MQ BENCH] Запуск локального HTTP mock-сервера (axum, zero network latency)...");
    let server = MockServer::start(mock_cfg).await;
    println!("[MQ BENCH] Сервер запущен: {}", server.base_url());

    struct BenchResult {
        threads: usize,
        elapsed_sec: f64,
        speedup: f64,
        serial_fraction: f64,
        total_cpu_pct: f32,
        per_core_cpu: Vec<f32>,
        peak_rss_mib: f64,
    }

    let mut results = Vec::new();
    let mut baseline_time = None;

    for &threads in &thread_counts {
        println!("\n>>> Тестирование при threads = {}...", threads);

        let temp_dir = tempfile::tempdir()?;
        let b_paths = MqPaths::with_root(temp_dir.path().join(".mq"));
        b_paths.ensure_dirs()?;

        let pool = Arc::new(ComputePool::new(threads));
        let cancel = Arc::new(CancelEpoch::new());
        let bus = EventBus::new();
        let net = Arc::new(NetEngine::with_components(
            NetConfig {
                max_connections: 64,
                ..Default::default()
            },
            Arc::new(BufferPool::new()),
            cancel.clone(),
            Some(bus.clone()),
        )?);
        let cas = CasStore::new(b_paths.clone());

        // Snapshot initial CPU counters (cross-platform: /proc/stat on Linux, sysinfo on Windows)
        let mut cpu_sampler = CpuSampler::new().ok();
        let bench_start = Instant::now();

        // 1. Install Game (3200+ assets, 110+ libs)
        let inst_dir = b_paths.instance_dir("bench_inst");
        let req = InstallRequest {
            mc_version: "1.21.1".to_string(),
            loader: ModLoaderKind::Vanilla,
            loader_version: None,
            instance_dir: inst_dir.clone(),
            mock_base_url: Some(server.base_url().to_string()),
        };
        let _install_summary = install_game(
            &req,
            &b_paths,
            &net,
            &cas,
            &pool,
            &cancel.snapshot(),
            Some(&bus),
        )
        .await?;

        // 2. Install Modpack (220+ mods)
        let mrpack_bytes = server.build_mrpack_bytes();
        let mrpack_file = temp_dir.path().join("bench.mrpack");
        std::fs::write(&mrpack_file, mrpack_bytes)?;
        let _modpack_summary = install_mrpack(
            &mrpack_file,
            &inst_dir,
            &b_paths,
            &net,
            &pool,
            &cancel.snapshot(),
            Some(&bus),
        )
        .await?;

        // 3. Deep Hash Verification (Verify all files in parallel via Rayon)
        let ver_path = inst_dir.join("resolved_version.json");
        let ver_bytes = std::fs::read(&ver_path)?;
        let ver: mq_meta::ResolvedVersion = serde_json::from_slice(&ver_bytes)?;

        let asset_index_path = b_paths
            .assets_dir()
            .join("indexes")
            .join(format!("{}.json", ver.asset_index.id));
        let asset_bytes = std::fs::read(&asset_index_path)?;
        let asset_index: mq_meta::AssetIndex = serde_json::from_slice(&asset_bytes)?;

        let targets = collect_instance_verify_targets(&b_paths, &inst_dir, &ver, &asset_index);
        let _verify_report =
            verify_files_parallel(&targets, &pool, &cancel.snapshot(), Some(&bus)).await?;

        // 4. Rayon Mod Jar Scanner (220+ mods metadata scan)
        let mods_dir = inst_dir.join("mods");
        let _scan_report = scan_mods_directory(&mods_dir, &pool, &cancel.snapshot()).await?;

        let elapsed_sec = bench_start.elapsed().as_secs_f64();

        // Sample final CPU utilization and RSS (cross-platform)
        let (total_cpu_pct, per_core_cpu, sampled_peak_rss) =
            match cpu_sampler.as_mut().and_then(|s| s.sample().ok()) {
                Some(snap) => (snap.total_pct, snap.per_core_pct, snap.peak_rss_mib),
                None => (0.0, Vec::new(), 0.0),
            };
        let peak_rss_mib = sampled_peak_rss.max(read_peak_rss_mib());

        let t1 = *baseline_time.get_or_insert(elapsed_sec);
        let speedup = compute_speedup(t1, elapsed_sec);
        let serial = estimate_serial_fraction(speedup, threads);

        println!(
            "  -> Завершено за {:.3} с | Ускорение: {:.2}x | CPU Total: {:.1}% | Peak RSS: {:.1} MiB",
            elapsed_sec, speedup, total_cpu_pct, peak_rss_mib
        );

        results.push(BenchResult {
            threads,
            elapsed_sec,
            speedup,
            serial_fraction: serial,
            total_cpu_pct,
            per_core_cpu,
            peak_rss_mib,
        });
    }

    println!("\n================================================================================");
    println!("                   ИТОГОВАЯ ТАБЛИЦА МАСШТАБИРУЕМОСТИ MQ");
    println!("================================================================================");
    println!(
        "| Потоки (p) | Время (с) | Ускорение S(p) | Амдал s  | CPU Загрузка | Peak RSS (MiB) |"
    );
    println!(
        "|------------|-----------|----------------|----------|--------------|----------------|"
    );
    for r in &results {
        println!(
            "| {:<10} | {:<9.3} | {:<14.2} | {:<8.3} | {:<12.1}% | {:<14.1} |",
            r.threads, r.elapsed_sec, r.speedup, r.serial_fraction, r.total_cpu_pct, r.peak_rss_mib
        );
    }
    println!("================================================================================");
    println!("\nПоядерная утилизация CPU:");
    for r in &results {
        print!("  threads={:<2}: [", r.threads);
        for (i, core) in r.per_core_cpu.iter().enumerate() {
            if i > 0 {
                print!(", ");
            }
            print!("cpu{}: {:.1}%", i, core);
        }
        println!("]");
    }
    println!("================================================================================");

    Ok(())
}

#[cfg(test)]
mod mrpack_cli_tests {
    use super::*;

    #[test]
    fn parses_positional_mrpack_argument() {
        let cli = Cli::try_parse_from(["mq", r"C:\Users\Player\Downloads\My Pack.mrpack"])
            .expect("should parse .mrpack path");
        assert!(cli.command.is_none());
        assert_eq!(
            cli.open_pack.as_deref(),
            Some(std::path::Path::new(
                r"C:\Users\Player\Downloads\My Pack.mrpack"
            ))
        );
        assert!(is_mrpack_arg(cli.open_pack.as_ref().unwrap()));

        let upper = std::path::Path::new("/tmp/Pack.MRPACK");
        assert!(is_mrpack_arg(upper));
        assert!(!is_mrpack_arg(std::path::Path::new("/tmp/Pack.zip")));
    }

    #[test]
    fn preserves_subcommands_and_bare_gui_launch() {
        let bare = Cli::try_parse_from(["mq"]).expect("bare mq");
        assert!(bare.command.is_none());
        assert!(bare.open_pack.is_none());

        let sub = Cli::try_parse_from(["mq", "about"]).expect("about subcommand");
        assert!(matches!(sub.command, Some(Commands::About)));
        assert!(sub.open_pack.is_none());

        let uninst = Cli::try_parse_from(["mq", "uninstall", "--purge", "--dry-run", "-y"])
            .expect("uninstall subcommand");
        match uninst.command {
            Some(Commands::Uninstall(u)) => {
                assert!(u.purge);
                assert!(u.dry_run);
                assert!(u.yes);
            }
            _ => panic!("expected Uninstall command"),
        }
    }

    #[test]
    fn forwards_mrpack_path_to_running_instance_ipc() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = MqPaths::with_root(tmp.path());
        paths.ensure_dirs().unwrap();

        let pack = tmp.path().join("demo.mrpack");
        assert!(!try_forward_mrpack_to_running_instance(&paths, &pack));

        let (rx, port_file) = start_mrpack_ipc_listener(&paths).expect("bind IPC listener");
        assert!(try_forward_mrpack_to_running_instance(&paths, &pack));

        let received = rx
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(2))
            .expect("receive forwarded .mrpack path");
        assert_eq!(received, pack);
        let _ = std::fs::remove_file(port_file);
    }

    #[test]
    fn console_attachment_skips_bare_gui_mrpack_and_after_update() {
        let os = |items: &[&str]| -> Vec<std::ffi::OsString> {
            items.iter().map(std::ffi::OsString::from).collect()
        };

        assert!(!should_attach_parent_console(&os(&["mq.exe"])));
        assert!(!should_attach_parent_console(&os(&[
            "mq.exe",
            "--after-update"
        ])));
        assert!(!should_attach_parent_console(&os(&[
            "mq.exe",
            r"C:\Users\Иван\Pack.mrpack"
        ])));
        assert!(!should_attach_parent_console(&os(&[
            "mq.exe",
            r"C:\Users\Иван\PACK.MRPACK"
        ])));

        assert!(should_attach_parent_console(&os(&["mq.exe", "--version"])));
        assert!(should_attach_parent_console(&os(&["mq.exe", "--help"])));
        assert!(should_attach_parent_console(&os(&["mq.exe", "doctor"])));
        assert!(should_attach_parent_console(&os(&[
            "mq.exe", "mods", "scan", "inst"
        ])));
        assert!(should_attach_parent_console(&os(&[
            "mq.exe",
            "launch",
            "inst",
            "--dry-run"
        ])));
    }

    #[test]
    fn strips_windows_verbatim_prefixes() {
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"\\?\C:\Users\Иван\pack.mrpack")),
            PathBuf::from(r"C:\Users\Иван\pack.mrpack")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\pack.mrpack")),
            PathBuf::from(r"\\server\share\pack.mrpack")
        );
        assert_eq!(
            strip_windows_verbatim_prefix(PathBuf::from("/tmp/pack.mrpack")),
            PathBuf::from("/tmp/pack.mrpack")
        );
    }

    #[test]
    fn parses_global_flags_before_and_after_subcommands() {
        let bare = Cli::try_parse_from(["mq"]).expect("bare mq");
        assert!(bare.command.is_none());
        assert!(bare.open_pack.is_none());
        assert_eq!(bare.backend, BackendChoice::Auto);
        assert_eq!(bare.threads, None);

        let pack = Cli::try_parse_from(["mq", "pack.mrpack"]).expect("pack.mrpack");
        assert!(pack.command.is_none());
        assert_eq!(
            pack.open_pack.as_deref(),
            Some(std::path::Path::new("pack.mrpack"))
        );

        let glow = Cli::try_parse_from(["mq", "--backend", "glow"]).expect("--backend glow");
        assert!(glow.command.is_none());
        assert!(glow.open_pack.is_none());
        assert_eq!(glow.backend, BackendChoice::Glow);

        let before = Cli::try_parse_from(["mq", "--threads", "8", "install", "1.21.1"])
            .expect("--threads before subcommand");
        assert_eq!(before.threads, Some(8));
        assert!(before.open_pack.is_none());
        match before.command {
            Some(Commands::Install(args)) => assert_eq!(args.version, "1.21.1"),
            other => panic!("expected Install subcommand, got {other:?}"),
        }

        let after = Cli::try_parse_from(["mq", "install", "1.21.1", "--threads", "8"])
            .expect("--threads after subcommand");
        assert_eq!(after.threads, Some(8));
        assert!(after.open_pack.is_none());
        match after.command {
            Some(Commands::Install(args)) => assert_eq!(args.version, "1.21.1"),
            other => panic!("expected Install subcommand, got {other:?}"),
        }
    }

    #[test]
    fn detects_os_and_cpu_non_empty() {
        assert!(!detect_os_pretty_name().trim().is_empty());
        assert!(!detect_cpu_model().trim().is_empty());
    }
}
