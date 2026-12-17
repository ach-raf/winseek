//! The fixed cleanup catalog. Every path is resolved here from documented locations / the owning
//! tool's env override; the UI only ever sends rule ids back.

use crate::{GuideCommand, Machine, RuleKind, RuleSpec, Tier};
use std::path::PathBuf;

const MS_STORAGE: &str = "https://support.microsoft.com/en-us/windows/experience/storage-filemanagement/manage-drive-space-with-storage-sense";
const MS_CLEANMGR: &str =
    "https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/cleanmgr";
const MS_WINSXS: &str = "https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/clean-up-the-winsxs-folder?view=windows-11";
const PIP_CACHE: &str = "https://pip.pypa.io/en/stable/cli/pip_cache/";
const NPM_CACHE: &str = "https://docs.npmjs.com/cli/v10/commands/npm-cache";
const YARN_CACHE: &str = "https://classic.yarnpkg.com/lang/en/docs/cli/cache/";
const PNPM_STORE: &str = "https://pnpm.io/cli/store";
const NUGET_LOCALS: &str =
    "https://learn.microsoft.com/en-us/dotnet/core/tools/dotnet-nuget-locals";
const HF_CACHE: &str = "https://huggingface.co/docs/huggingface_hub/guides/manage-cache";
const PLAYWRIGHT: &str = "https://playwright.dev/docs/browsers";
const AVD_MANAGER: &str = "https://developer.android.com/tools/avdmanager";

/// Shown in every cache rule's "what winseek touches" line (the exact roots are listed under it).
const WHY_CACHE: &str = "Only the cache folders listed below are touched. Your own files (Documents, Desktop, Pictures, Downloads) and other apps' data are never touched.";

fn ps(s: &str) -> String {
    s.replace('\'', "''")
}

fn path_list(roots: &[PathBuf]) -> String {
    roots
        .iter()
        .map(|r| format!("'{}'", ps(&r.to_string_lossy())))
        .collect::<Vec<_>>()
        .join(", ")
}

fn ps_delete_commands(roots: &[PathBuf]) -> Vec<GuideCommand> {
    if roots.is_empty() {
        return Vec::new();
    }
    let list = path_list(roots);
    vec![
        GuideCommand {
            label: "Preview (PowerShell, deletes nothing)".into(),
            text: format!(
                "Get-ChildItem -LiteralPath {list} -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -WhatIf"
            ),
        },
        GuideCommand {
            label: "Delete the folders' contents (PowerShell)".into(),
            text: format!(
                "Get-ChildItem -LiteralPath {list} -Force -ErrorAction SilentlyContinue | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue"
            ),
        },
    ]
}

fn cmd(label: &str, text: String) -> GuideCommand {
    GuideCommand {
        label: label.to_string(),
        text,
    }
}

fn dedupe_roots(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for r in roots {
        if !out.iter().any(|x| {
            x.to_string_lossy()
                .eq_ignore_ascii_case(&r.to_string_lossy())
        }) {
            out.push(r);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn cache_rule(
    out: &mut Vec<RuleSpec>,
    id: &'static str,
    title: &'static str,
    tier: Tier,
    summary: &'static str,
    impact: &'static str,
    why: &'static str,
    docs: &'static str,
    roots: Vec<PathBuf>,
    tool_cmds: Vec<GuideCommand>,
) {
    let roots = dedupe_roots(roots);
    let mut commands = tool_cmds;
    commands.extend(ps_delete_commands(&roots));
    out.push(RuleSpec {
        id,
        title,
        tier,
        kind: RuleKind::Cache,
        summary,
        impact,
        why,
        docs,
        roots,
        age_days: None,
        needs_admin: false,
        commands,
    });
}

fn pip_prefix(m: &Machine) -> Option<&'static str> {
    if m.tools.py {
        Some("py -m pip")
    } else if m.tools.python {
        Some("python -m pip")
    } else {
        None
    }
}

fn hf_root(m: &Machine) -> PathBuf {
    if let Some(hub) = m.overrides.get("HF_HUB_CACHE") {
        return hub.clone();
    }
    let home = m.override_or("HF_HOME", m.profile(".cache\\huggingface"));
    home.join("hub")
}

fn android_avd_root(m: &Machine) -> PathBuf {
    if let Some(p) = m.overrides.get("ANDROID_AVD_HOME") {
        return p.clone();
    }
    let user_home = m.override_or("ANDROID_USER_HOME", m.profile(".android"));
    user_home.join("avd")
}

/// The whole catalog for one machine, in display order: safe caches, re-downloadable caches,
/// then the Windows system tools.
pub fn catalog(m: &Machine) -> Vec<RuleSpec> {
    let mut out = Vec::new();

    // ---- Tier 0: safe caches (rebuild automatically) ------------------------------------------
    let temp = m.temp.clone();
    let temp_ps = ps(&temp.to_string_lossy());
    let temp_cmds = vec![
        cmd(
            "Preview old files (PowerShell, deletes nothing)",
            format!(
                "$cutoff = (Get-Date).AddDays(-7)\nGet-ChildItem -LiteralPath '{temp_ps}' -Force -Recurse -ErrorAction SilentlyContinue | Where-Object {{ -not $_.PSIsContainer -and $_.LastWriteTime -lt $cutoff }} | Remove-Item -Force -WhatIf"
            ),
        ),
        cmd(
            "Delete files older than 7 days (PowerShell)",
            format!(
                "$cutoff = (Get-Date).AddDays(-7)\nGet-ChildItem -LiteralPath '{temp_ps}' -Force -Recurse -ErrorAction SilentlyContinue | Where-Object {{ -not $_.PSIsContainer -and $_.LastWriteTime -lt $cutoff }} | Remove-Item -Force -ErrorAction SilentlyContinue"
            ),
        ),
    ];
    out.push(RuleSpec {
        id: "temp",
        title: "Temporary files",
        tier: Tier::Safe,
        kind: RuleKind::Cache,
        summary: "Files apps left in your Temp folder more than 7 days ago",
        impact: "Apps recreate temporary files as needed. Files still in use are skipped.",
        why: "Only files older than 7 days in your user Temp folder are removed; open files are skipped and other system temp folders are not touched.",
        docs: MS_STORAGE,
        roots: vec![temp],
        age_days: Some(7),
        needs_admin: false,
        commands: temp_cmds,
    });

    cache_rule(
        &mut out,
        "nvidia-dxcache",
        "NVIDIA DirectX shader cache",
        Tier::Safe,
        "Compiled shaders NVIDIA keeps for your games and apps",
        "Games rebuild their shaders on next launch; the first launch after cleaning may be slower.",
        WHY_CACHE,
        MS_STORAGE,
        vec![m.local("NVIDIA\\DXCache")],
        vec![],
    );
    cache_rule(
        &mut out,
        "amd-dxcache",
        "AMD DirectX shader cache",
        Tier::Safe,
        "Compiled shaders AMD keeps for your games and apps",
        "Games rebuild their shaders on next launch; the first launch after cleaning may be slower.",
        WHY_CACHE,
        MS_STORAGE,
        vec![m.local("AMD\\DxCache")],
        vec![],
    );
    cache_rule(
        &mut out,
        "intel-shadercache",
        "Intel shader cache",
        Tier::Safe,
        "Compiled shaders Intel keeps for your games and apps",
        "Games rebuild their shaders on next launch; the first launch after cleaning may be slower.",
        WHY_CACHE,
        MS_STORAGE,
        vec![m.local("Intel\\ShaderCache")],
        vec![],
    );

    let mut pip_cmds = Vec::new();
    if let Some(pip) = pip_prefix(m) {
        pip_cmds.push(cmd("See cache size", format!("{pip} cache info")));
        pip_cmds.push(cmd("Clear the pip cache", format!("{pip} cache purge")));
    }
    cache_rule(
        &mut out,
        "pip-cache",
        "pip cache",
        Tier::Safe,
        "Downloaded Python wheels and HTTP metadata",
        "pip downloads packages again next time you install or build something.",
        WHY_CACHE,
        PIP_CACHE,
        vec![m.override_or("PIP_CACHE_DIR", m.local("pip\\Cache"))],
        pip_cmds,
    );

    let mut npm_cmds = Vec::new();
    if m.tools.npm {
        npm_cmds.push(cmd("Verify the npm cache", "npm cache verify".into()));
        npm_cmds.push(cmd("Clear the npm cache", "npm cache clean --force".into()));
    }
    cache_rule(
        &mut out,
        "npm-cache",
        "npm cache",
        Tier::Safe,
        "Package tarballs and registry data npm keeps",
        "npm downloads packages again next time you install.",
        WHY_CACHE,
        NPM_CACHE,
        vec![m.override_or("NPM_CONFIG_CACHE", m.local("npm-cache"))],
        npm_cmds,
    );

    let mut yarn_cmds = Vec::new();
    if m.tools.yarn {
        yarn_cmds.push(cmd("Where the cache is", "yarn cache dir".into()));
        yarn_cmds.push(cmd("Clear the Yarn cache", "yarn cache clean".into()));
    }
    cache_rule(
        &mut out,
        "yarn-cache",
        "Yarn cache",
        Tier::Safe,
        "Packages Yarn downloaded into its global cache",
        "Yarn downloads packages again next time you install.",
        WHY_CACHE,
        YARN_CACHE,
        vec![m.override_or("YARN_CACHE_FOLDER", m.local("Yarn\\Cache"))],
        yarn_cmds,
    );

    let mut pnpm_cmds = Vec::new();
    if m.tools.pnpm {
        pnpm_cmds.push(cmd("Where the store is", "pnpm store path".into()));
        pnpm_cmds.push(cmd(
            "Remove unreferenced packages (keeps your projects working)",
            "pnpm store prune".into(),
        ));
    }
    cache_rule(
        &mut out,
        "pnpm-caches",
        "pnpm store and cache",
        Tier::Safe,
        "pnpm's content-addressable store and download cache",
        "pnpm downloads packages again next time you install; existing node_modules stay intact.",
        WHY_CACHE,
        PNPM_STORE,
        vec![
            m.local("pnpm\\store"),
            m.local("pnpm-cache"),
            m.profile(".pnpm-store"),
        ],
        pnpm_cmds,
    );

    cache_rule(
        &mut out,
        "winseek-verify",
        "winseek verification copy",
        Tier::Safe,
        "Leftover copy of winseek's app data from a verification run",
        "Only the verification copy is removed; your installed winseek data lives elsewhere.",
        "Only the verification folder listed below is touched; your real winseek app data is stored under AppData\\Local\\winseek and is not touched here.",
        MS_STORAGE,
        vec![m.local("winseek-verify")],
        vec![],
    );

    // ---- Tier 1: re-downloadable / rebuildable ------------------------------------------------
    let mut hf_cmds = Vec::new();
    if m.tools.hf {
        hf_cmds.push(cmd("List cached models", "hf cache ls".into()));
        hf_cmds.push(cmd(
            "Preview cleanup (deletes nothing)",
            "hf cache prune --dry-run".into(),
        ));
        hf_cmds.push(cmd(
            "Remove unreferenced models and incomplete downloads",
            "hf cache prune --yes".into(),
        ));
    }
    cache_rule(
        &mut out,
        "hf-cache",
        "Hugging Face models",
        Tier::Rebuildable,
        "Models, datasets and spaces downloaded through Hugging Face",
        "Hugging Face downloads them again the next time a model is needed.",
        WHY_CACHE,
        HF_CACHE,
        vec![hf_root(m)],
        hf_cmds,
    );

    cache_rule(
        &mut out,
        "lm-studio",
        "LM Studio models",
        Tier::Rebuildable,
        "Local LLM models LM Studio downloaded",
        "LM Studio must download the models again before you can chat with them.",
        WHY_CACHE,
        "https://lmstudio.ai/docs",
        vec![m.profile(".cache\\lm-studio")],
        vec![],
    );

    let mut gradle_cmds = Vec::new();
    if m.tools.gradle {
        gradle_cmds.push(cmd("Stop Gradle daemons first", "gradle --stop".into()));
    }
    cache_rule(
        &mut out,
        "gradle-caches",
        "Gradle caches",
        Tier::Rebuildable,
        "Downloaded dependencies and build caches for Gradle projects",
        "The next Gradle build downloads dependencies again and may take longer.",
        WHY_CACHE,
        "https://docs.gradle.org/current/userguide/dependency_management.html",
        vec![m
            .override_or("GRADLE_USER_HOME", m.profile(".gradle"))
            .join("caches")],
        gradle_cmds,
    );

    cache_rule(
        &mut out,
        "maven-repo",
        "Maven local repository",
        Tier::Rebuildable,
        "JARs and POMs Maven downloaded into .m2",
        "The next Maven build downloads those dependencies again.",
        WHY_CACHE,
        "https://maven.apache.org/guides/introduction/introduction-to-repositories.html",
        vec![m.profile(".m2\\repository")],
        vec![],
    );

    cache_rule(
        &mut out,
        "cargo-registry",
        "Cargo registry cache",
        Tier::Rebuildable,
        "Crates and crate sources Cargo downloaded",
        "Cargo downloads the crates again the next time you build.",
        WHY_CACHE,
        "https://doc.rust-lang.org/cargo/",
        vec![m
            .override_or("CARGO_HOME", m.profile(".cargo"))
            .join("registry")],
        vec![],
    );

    let mut nuget_cmds = Vec::new();
    if m.tools.dotnet {
        nuget_cmds.push(cmd(
            "See cache paths",
            "dotnet nuget locals global-packages --list".into(),
        ));
        nuget_cmds.push(cmd(
            "Clear the NuGet package cache",
            "dotnet nuget locals global-packages --clear".into(),
        ));
    }
    cache_rule(
        &mut out,
        "nuget-packages",
        "NuGet package cache",
        Tier::Rebuildable,
        "NuGet packages cached in your user profile",
        ".NET restore downloads the packages again on the next build.",
        WHY_CACHE,
        NUGET_LOCALS,
        vec![m.override_or("NUGET_PACKAGES", m.profile(".nuget\\packages"))],
        nuget_cmds,
    );

    let mut pw_cmds = Vec::new();
    if m.tools.npx {
        pw_cmds.push(cmd(
            "List installed browsers",
            "npx playwright install --list".into(),
        ));
        pw_cmds.push(cmd(
            "Uninstall Playwright browsers",
            "npx playwright uninstall --all".into(),
        ));
    }
    cache_rule(
        &mut out,
        "playwright-browsers",
        "Playwright browsers",
        Tier::Rebuildable,
        "Chromium, Firefox and WebKit binaries Playwright downloaded",
        "Run npx playwright install the next time you need those browsers.",
        WHY_CACHE,
        PLAYWRIGHT,
        vec![m.override_or("PLAYWRIGHT_BROWSERS_PATH", m.local("ms-playwright"))],
        pw_cmds,
    );

    let mut avd_cmds = Vec::new();
    if m.tools.avdmanager {
        avd_cmds.push(cmd(
            "List emulators (if cmdline-tools are on PATH)",
            "avdmanager list avd".into(),
        ));
        avd_cmds.push(cmd(
            "Delete one emulator (replace NAME with its name)",
            "avdmanager delete avd -n NAME".into(),
        ));
    }
    cache_rule(
        &mut out,
        "android-avds",
        "Android emulator images",
        Tier::Rebuildable,
        "Virtual devices (AVDs) created by Android Studio",
        "Android Studio must download the system image and recreate the emulator to use it again. Close any running emulator first.",
        "Only the emulator image folder listed below is touched; your Android projects and SDK are not affected.",
        AVD_MANAGER,
        vec![android_avd_root(m)],
        avd_cmds,
    );

    cache_rule(
        &mut out,
        "yue2-data",
        "YuE2 Studio runtime data",
        Tier::Rebuildable,
        "YuE2 Studio models and karaoke runtime",
        "YuE2 Studio downloads its models and runtime again when you next use it. Close YuE2 Studio first.",
        "Only the YuE2 Studio data folder listed below is touched; your own generated files are not in this folder.",
        MS_STORAGE,
        vec![m.local("YuE2 Studio\\data")],
        vec![],
    );

    for (id, title, dir) in [
        ("cache-puppeteer", "Puppeteer browsers", "puppeteer"),
        ("cache-codex-runtimes", "Codex runtimes", "codex-runtimes"),
        ("cache-clip", "CLIP models", "clip"),
        ("cache-whisper", "Whisper models", "whisper"),
        ("cache-torch", "Torch cache", "torch"),
        ("cache-hyperframes", "HyperFrames cache", "hyperframes"),
    ] {
        cache_rule(
            &mut out,
            id,
            title,
            Tier::Rebuildable,
            "Downloaded runtime cache under .cache",
            "Downloaded again the next time the tool needs it.",
            WHY_CACHE,
            MS_STORAGE,
            vec![m.profile(&format!(".cache\\{dir}"))],
            vec![],
        );
    }

    // ---- Tier 2: Windows system cleanup (official tools, admin) --------------------------------
    out.push(RuleSpec {
        id: "windows-cleanmgr",
        title: "Windows Disk Cleanup (system files)",
        tier: Tier::System,
        kind: RuleKind::Cleanmgr,
        summary: "Microsoft's own tool for Windows Update cleanup, previous installations, Delivery Optimization and more.",
        impact: "Opens Windows Disk Cleanup as administrator. You pick the categories inside it; cleaning there is permanent.",
        why: "Winseek only opens Microsoft's tool (cleanmgr.exe); Windows shows and deletes the files, never winseek.",
        docs: MS_CLEANMGR,
        roots: vec![],
        age_days: None,
        needs_admin: true,
        commands: vec![
            cmd(
                "Choose categories and save a preset (opens a window)",
                "cleanmgr /sageset:1".into(),
            ),
            cmd("Run the saved preset", "cleanmgr /sagerun:1".into()),
        ],
    });

    out.push(RuleSpec {
        id: "winsxs-dism",
        title: "Windows component store (WinSxS)",
        tier: Tier::System,
        kind: RuleKind::Dism,
        summary: "Removes superseded Windows update components that Microsoft's DISM tool marks safe to clean.",
        impact: "Runs DISM as administrator. Already-installed updates cannot be uninstalled afterwards. Never delete WinSxS files by hand.",
        why: "Winseek only runs Microsoft's DISM cleanup command; it never deletes anything inside Windows\\WinSxS itself.",
        docs: MS_WINSXS,
        roots: vec![],
        age_days: None,
        needs_admin: true,
        commands: vec![
            cmd(
                "Analyze the component store (admin terminal)",
                "Dism.exe /Online /Cleanup-Image /AnalyzeComponentStore".into(),
            ),
            cmd(
                "Clean up superseded components (admin terminal)",
                "Dism.exe /Online /Cleanup-Image /StartComponentCleanup".into(),
            ),
        ],
    });

    out
}
