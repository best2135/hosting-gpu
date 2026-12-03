//! Finds installed engines, checks the ones an owner adds, and merges both
//! with `--engine` flags.

use std::{
    collections::HashSet,
    env, fs,
    path::{self, Path, PathBuf},
    time::Duration,
};

use protocol::{Engine, EngineInstall, EngineSource};
use serde_json::Value;
use tracing::warn;

use crate::{
    hardware::{PROBE_TIMEOUT, Probe},
    state::{SavedEngine, StateDir},
};

/// A cold Blender start on Windows can take several seconds, and the owner is
/// waiting on this one probe rather than a whole startup scan.
const ADD_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Engines in standard install locations and Blender on `PATH`.
pub(crate) fn detect(probe: &Probe) -> Vec<EngineInstall> {
    let (standard_blender, editors) = standard_installs();
    let blender_name = format!("blender{}", env::consts::EXE_SUFFIX);
    let path = env::var_os("PATH");
    let blender = path
        .iter()
        .flat_map(env::split_paths)
        .map(|dir| dir.join(&blender_name))
        .chain(standard_blender);
    collect_installs(editors, blender, probe)
}

fn standard_installs() -> (Vec<PathBuf>, Vec<EngineInstall>) {
    let mut blender = Vec::new();
    let mut editors = Vec::new();
    match env::consts::OS {
        "windows" => {
            if let Some(root) = env::var_os("ProgramFiles").map(PathBuf::from) {
                blender.extend(
                    child_dirs(&root.join("Blender Foundation"), "Blender")
                        .into_iter()
                        .map(|dir| dir.join("blender.exe")),
                );
                editors.extend(unreal_installs(&root.join("Epic Games"), "windows"));
                editors.extend(unity_installs(
                    &root.join("Unity").join("Hub").join("Editor"),
                ));
            }
            if let Some(root) = env::var_os("ProgramFiles(x86)").map(PathBuf::from) {
                blender.push(
                    root.join("Steam")
                        .join("steamapps")
                        .join("common")
                        .join("Blender")
                        .join("blender.exe"),
                );
            }
            if let Some(root) = env::var_os("ProgramData").map(PathBuf::from)
                && let Ok(contents) = fs::read_to_string(
                    root.join("Epic")
                        .join("UnrealEngineLauncher")
                        .join("LauncherInstalled.dat"),
                )
            {
                editors.extend(
                    launcher_entries(&contents)
                        .into_iter()
                        .filter_map(|(dir, app)| unreal_install(&dir, "windows", app.as_deref())),
                );
            }
            if let Some(root) = env::var_os("APPDATA").map(PathBuf::from)
                && let Ok(contents) =
                    fs::read_to_string(root.join("UnityHub").join("secondaryInstallPath.json"))
                && let Some(dir) = unity_hub_path(&contents)
            {
                editors.extend(unity_installs(&dir));
            }
        }
        "macos" => {
            let bundle = Path::new("Applications").join("Blender.app");
            blender.push(bundle_binary(&Path::new("/").join(&bundle), "Blender"));
            if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
                blender.push(bundle_binary(&home.join(&bundle), "Blender"));
            }
            editors.extend(unreal_installs(
                Path::new("/Users/Shared/Epic Games"),
                "macos",
            ));
            editors.extend(unity_installs(Path::new("/Applications/Unity/Hub/Editor")));
        }
        "linux" => {
            blender.push(PathBuf::from("/snap/bin/blender"));
            if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
                editors.extend(unity_installs(
                    &home.join("Unity").join("Hub").join("Editor"),
                ));
            }
        }
        _ => {}
    }
    (blender, editors)
}

fn child_dirs(root: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort_unstable();
    dirs
}

fn launcher_entries(contents: &str) -> Vec<(PathBuf, Option<String>)> {
    let Some(json) = parse_json(contents) else {
        return Vec::new();
    };
    json["InstallationList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let app = entry["AppName"].as_str()?.strip_prefix("UE_")?;
            let dir = PathBuf::from(entry["InstallLocation"].as_str()?);
            dir.is_absolute().then(|| (dir, major_minor(app)))
        })
        .collect()
}

fn unity_hub_path(contents: &str) -> Option<PathBuf> {
    let json = parse_json(contents)?;
    let path = PathBuf::from(json.as_str()?);
    path.is_absolute().then_some(path)
}

fn parse_json(contents: &str) -> Option<Value> {
    serde_json::from_str(contents.trim_start_matches('\u{feff}')).ok()
}

fn build_version(contents: &str) -> Option<String> {
    let json = parse_json(contents)?;
    let major = json["MajorVersion"].as_u64()?;
    let minor = json["MinorVersion"].as_u64()?;
    Some(match json["PatchVersion"].as_u64() {
        Some(patch) => format!("{major}.{minor}.{patch}"),
        None => format!("{major}.{minor}"),
    })
}

fn major_minor(version: &str) -> Option<String> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    Some(format!("{major}.{minor}"))
}

fn unreal_install(root: &Path, os: &str, launcher_version: Option<&str>) -> Option<EngineInstall> {
    let path = executable_path(Engine::Unreal, root, os)?;
    let version = unreal_build_version(root)
        .or_else(|| major_minor(root.file_name()?.to_str()?.strip_prefix("UE_")?))
        .or_else(|| launcher_version.map(str::to_owned))?;
    Some(EngineInstall {
        engine: Engine::Unreal,
        version,
        path: path.to_str()?.into(),
        source: EngineSource::Detected,
    })
}

fn unreal_build_version(root: &Path) -> Option<String> {
    let contents =
        fs::read_to_string(root.join("Engine").join("Build").join("Build.version")).ok()?;
    build_version(&contents)
}

fn unreal_installs<'a>(root: &Path, os: &'a str) -> impl Iterator<Item = EngineInstall> + 'a {
    child_dirs(root, "UE_")
        .into_iter()
        .filter_map(move |dir| unreal_install(&dir, os, None))
}

fn unity_installs(root: &Path) -> impl Iterator<Item = EngineInstall> {
    child_dirs(root, "").into_iter().filter_map(|dir| {
        let path = executable_path(Engine::Unity, &dir, env::consts::OS)?;
        Some(EngineInstall {
            engine: Engine::Unity,
            version: editor_version(Engine::Unity, &path).unwrap_or_else(|| "unknown".into()),
            path: path.to_str()?.into(),
            source: EngineSource::Detected,
        })
    })
}

pub(crate) fn executable(engine: Engine, path: &Path) -> PathBuf {
    executable_path(engine, path, env::consts::OS).unwrap_or_else(|| path.to_owned())
}

fn bundle_binary(bundle: &Path, name: &str) -> PathBuf {
    bundle.join("Contents").join("MacOS").join(name)
}

fn is_app_bundle(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

fn executable_name(name: &str, os: &str) -> String {
    if os == "windows" {
        format!("{name}.exe")
    } else {
        name.into()
    }
}

fn unreal_in(dir: &Path, editor: &str, os: &str) -> Option<PathBuf> {
    let cmd = format!("{editor}-Cmd");
    let bundle = dir.join(format!("{editor}.app"));
    let mut candidates = vec![dir.join(executable_name(&cmd, os))];
    if os == "macos" {
        candidates.extend([
            bundle_binary(&dir.join(format!("{cmd}.app")), &cmd),
            bundle_binary(&bundle, &cmd),
        ]);
    }
    candidates.push(dir.join(executable_name(editor, os)));
    if os == "macos" {
        candidates.push(bundle_binary(&bundle, editor));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn executable_path(engine: Engine, path: &Path, os: &str) -> Option<PathBuf> {
    // Rebuild with native path separators, including paths pasted with forward slashes.
    let path: PathBuf = path.components().collect();
    if path.is_file() {
        let name = path.file_name()?.to_str()?;
        return match engine {
            Engine::Unreal => ["UnrealEditor", "UE4Editor"]
                .into_iter()
                .find_map(|editor| {
                    let cmd = executable_name(&format!("{editor}-Cmd"), os);
                    if !name.eq_ignore_ascii_case(&cmd)
                        && !name.eq_ignore_ascii_case(&executable_name(editor, os))
                    {
                        return None;
                    }
                    let dir = path.parent()?;
                    let bundle_parent = dir
                        .parent()
                        .filter(|contents| contents.ends_with("Contents"))
                        .and_then(Path::parent)
                        .filter(|bundle| is_app_bundle(bundle))
                        .filter(|_| os == "macos")
                        .and_then(Path::parent);
                    unreal_in(bundle_parent.unwrap_or(dir), editor, os)
                        .or_else(|| {
                            let sibling = dir.join(cmd);
                            sibling.is_file().then_some(sibling)
                        })
                        .or_else(|| Some(path.clone()))
                }),
            Engine::Unity => name
                .eq_ignore_ascii_case(&executable_name("Unity", os))
                .then_some(path),
            Engine::Blender => Some(path),
        };
    }
    if !path.is_dir() {
        return None;
    }
    if os == "macos" && is_app_bundle(&path) {
        return match engine {
            Engine::Blender => Some(bundle_binary(&path, "Blender")).filter(|exe| exe.is_file()),
            Engine::Unity => Some(bundle_binary(&path, "Unity")).filter(|exe| exe.is_file()),
            Engine::Unreal => ["UnrealEditor", "UE4Editor"]
                .into_iter()
                .find_map(|editor| {
                    let cmd = bundle_binary(&path, &format!("{editor}-Cmd"));
                    let gui = bundle_binary(&path, editor);
                    [cmd, gui]
                        .into_iter()
                        .find(|exe| exe.is_file())
                        .and_then(|exe| executable_path(engine, &exe, os))
                }),
        };
    }
    match engine {
        Engine::Unreal => {
            let platform = match os {
                "windows" => "Win64",
                "macos" => "Mac",
                _ => "Linux",
            };
            let binaries = Path::new("Binaries").join(platform);
            [
                path.join("Engine").join(&binaries),
                path.join(&binaries),
                path,
            ]
            .into_iter()
            .find_map(|dir| {
                ["UnrealEditor", "UE4Editor"]
                    .into_iter()
                    .find_map(|editor| unreal_in(&dir, editor, os))
            })
        }
        Engine::Unity => [path.join("Editor"), path].into_iter().find_map(|dir| {
            let direct = dir.join(executable_name("Unity", os));
            let bundle = bundle_binary(&dir.join("Unity.app"), "Unity");
            [direct, bundle].into_iter().find(|exe| exe.is_file())
        }),
        Engine::Blender => [
            path.join(executable_name("blender", os)),
            bundle_binary(&path.join("Blender.app"), "Blender"),
        ]
        .into_iter()
        .find(|exe| exe.is_file()),
    }
}

fn path_key(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|_| path::absolute(path))
        .unwrap_or_else(|_| path.to_owned())
}

fn install_path_key(engine: Engine, path: &str) -> PathBuf {
    path_key(&executable(engine, Path::new(clean_path(path))))
}

fn install_key(install: &EngineInstall) -> PathBuf {
    install_path_key(install.engine, &install.path)
}

/// The first install of each executable, so earlier entries win.
fn merge<'a>(installs: impl IntoIterator<Item = &'a EngineInstall>) -> Vec<EngineInstall> {
    let mut seen = HashSet::new();
    installs
        .into_iter()
        .filter(|install| seen.insert(install_key(install)))
        .cloned()
        .collect()
}

fn collect_installs(
    editors: impl IntoIterator<Item = EngineInstall>,
    blender: impl IntoIterator<Item = PathBuf>,
    probe: &Probe,
) -> Vec<EngineInstall> {
    let editors: Vec<_> = editors.into_iter().collect();
    let mut installs = merge(&editors);
    let mut seen: HashSet<_> = installs.iter().map(install_key).collect();
    for path in blender.into_iter().take_while(|_| !probe.cancelled()) {
        let Ok(path) = path::absolute(path) else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let Some(launch_path) = path.to_str() else {
            continue;
        };
        let key = path_key(&path);
        if seen.contains(&key) {
            continue;
        }
        if let Some(version) = blender_version(&path, PROBE_TIMEOUT, probe) {
            seen.insert(key);
            installs.push(EngineInstall {
                engine: Engine::Blender,
                version,
                path: launch_path.into(),
                source: EngineSource::Detected,
            });
        }
    }
    installs
}

/// Every engine this agent offers. An executable listed by more than one
/// source shows once, from the first of flags, custom, detected.
pub(crate) struct EngineSet {
    flags: Vec<EngineInstall>,
    custom: Vec<EngineInstall>,
    detected: Vec<EngineInstall>,
}

impl EngineSet {
    /// Re-probes each engine saved in `state`. One that no longer checks out
    /// stays saved, since its drive may only be unplugged.
    pub(crate) fn load(
        flags: Vec<EngineInstall>,
        state: &StateDir,
        detected: Vec<EngineInstall>,
        probe: &Probe,
    ) -> Self {
        let saved = state.saved_engines().unwrap_or_else(|e| {
            warn!("ignoring saved engines: {e:#}");
            Vec::new()
        });
        let custom = saved
            .into_iter()
            .take_while(|_| !probe.cancelled())
            .filter_map(|saved| {
                resolve(saved.engine, &saved.path, probe)
                    .inspect_err(|e| warn!(path = saved.path, "skipping saved engine: {e}"))
                    .ok()
                    .map(|mut install| {
                        if let Some(version) = saved.version {
                            install.version = version;
                        }
                        install
                    })
            })
            .collect();
        EngineSet {
            flags,
            custom,
            detected,
        }
    }

    pub(crate) fn list(&self) -> Vec<EngineInstall> {
        merge(self.flags.iter().chain(&self.custom).chain(&self.detected))
    }

    /// Saves `install`, which `resolve` checked. Adding a custom path again
    /// replaces it.
    pub(crate) fn add(
        &mut self,
        state: &StateDir,
        mut install: EngineInstall,
        version: Option<String>,
    ) -> Result<EngineInstall, String> {
        let key = install_key(&install);
        if let Some(existing) = self
            .list()
            .into_iter()
            .find(|e| e.source != EngineSource::Custom && install_key(e) == key)
        {
            return Err(already_listed(&existing));
        }
        let mut saved = state.saved_engines().map_err(|e| format!("{e:#}"))?;
        saved.retain(|s| install_path_key(s.engine, &s.path) != key);
        let version = version
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        if let Some(version) = &version {
            install.version.clone_from(version);
        }
        saved.push(SavedEngine {
            engine: install.engine,
            path: install.path.clone(),
            version,
        });
        state.save_engines(&saved).map_err(|e| format!("{e:#}"))?;
        self.custom.retain(|e| install_key(e) != key);
        self.custom.push(install.clone());
        Ok(install)
    }

    /// Forgets a custom engine. Flags and detected installs stay.
    pub(crate) fn remove(&mut self, state: &StateDir, path: &str) -> Result<EngineInstall, String> {
        let key = |engine| install_path_key(engine, path);
        let mut saved = state.saved_engines().map_err(|e| format!("{e:#}"))?;
        let Some(index) = saved
            .iter()
            .position(|s| install_path_key(s.engine, &s.path) == key(s.engine))
        else {
            return Err(
                match self
                    .list()
                    .into_iter()
                    .find(|e| install_key(e) == key(e.engine))
                {
                    Some(existing) => already_listed(&existing),
                    None => "No engine was added from the dashboard at this path.".into(),
                },
            );
        };
        let removed = saved.remove(index);
        let key = key(removed.engine);
        state.save_engines(&saved).map_err(|e| format!("{e:#}"))?;
        let install = match self.custom.iter().position(|e| install_key(e) == key) {
            Some(i) => self.custom.remove(i),
            None => EngineInstall {
                engine: removed.engine,
                version: String::new(),
                path: removed.path,
                source: EngineSource::Custom,
            },
        };
        Ok(install)
    }
}

fn already_listed(install: &EngineInstall) -> String {
    let name = format!("{} {}", engine_name(install.engine), install.version);
    match install.source {
        EngineSource::Flag => {
            format!("{name} at this path comes from the agent's --engine flag.")
        }
        _ => format!("{name} at this path is already listed (found automatically)."),
    }
}

fn engine_name(engine: Engine) -> &'static str {
    match engine {
        Engine::Blender => "Blender",
        Engine::Unreal => "Unreal Engine",
        Engine::Unity => "Unity",
    }
}

/// `raw` without surrounding whitespace or the quotes Explorer's "Copy as path" adds.
fn clean_path(raw: &str) -> &str {
    raw.trim().trim_matches(['"', '\'']).trim()
}

/// Checks that `raw` names `engine` on this host, as its executable or a
/// folder that holds it, and finds its version. Blocks for up to
/// `ADD_PROBE_TIMEOUT` while Blender answers `--version`.
pub(crate) fn resolve(engine: Engine, raw: &str, probe: &Probe) -> Result<EngineInstall, String> {
    let name = engine_name(engine);
    let cleaned = clean_path(raw);
    if cleaned.is_empty() {
        return Err(format!("Enter the path to {name}'s executable."));
    }
    let given = Path::new(cleaned);
    if !given.is_absolute() {
        return Err("Use the full path, starting from the drive or /.".into());
    }
    let exe = executable_path(engine, given, env::consts::OS).ok_or_else(|| {
        if given.is_dir() {
            format!("That folder doesn't hold the {name} executable.")
        } else if given.is_file() {
            format!("That file is not the {name} editor.")
        } else {
            "Nothing exists at that path on this host.".into()
        }
    })?;
    let path = exe
        .to_str()
        .ok_or_else(|| "That path is not valid Unicode.".to_string())?
        .to_owned();
    let version = match engine {
        Engine::Blender => blender_version(&exe, ADD_PROBE_TIMEOUT, probe)
            .ok_or("That file didn't answer --version like Blender does.")?,
        Engine::Unreal | Engine::Unity => {
            editor_version(engine, &exe).unwrap_or_else(|| "unknown".into())
        }
    };
    Ok(EngineInstall {
        engine,
        version,
        path,
        source: EngineSource::Custom,
    })
}

/// Unreal's `Engine/Build/Build.version` or a `UE_5.4` folder, and Unity's
/// Hub folder named for its version, searched upward from the executable.
fn editor_version(engine: Engine, exe: &Path) -> Option<String> {
    let dirs = || exe.ancestors().skip(1);
    match engine {
        Engine::Unreal => dirs().find_map(unreal_build_version).or_else(|| {
            dirs().find_map(|dir| major_minor(dir.file_name()?.to_str()?.strip_prefix("UE_")?))
        }),
        Engine::Unity => unity_bundle_version(exe).or_else(|| {
            dirs().find_map(|dir| {
                let name = dir.file_name()?.to_str()?;
                is_unity_version(name).then(|| name.to_owned())
            })
        }),
        Engine::Blender => None,
    }
}

fn is_unity_version(name: &str) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let Some((numeric, build)) = name.split_once(['a', 'b', 'f', 'p']) else {
        return false;
    };
    // China editions add a suffix such as "2022.3.60f1c1".
    let build = match build.split_once('c') {
        Some((build, china)) if digits(china) => build,
        _ => build,
    };
    digits(build) && numeric.split('.').count() == 3 && numeric.split('.').all(digits)
}

fn unity_bundle_version(exe: &Path) -> Option<String> {
    let bundle = exe
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "Unity.app"))?;
    let plist = plist::Value::from_file(bundle.join("Contents").join("Info.plist")).ok()?;
    let info = plist.as_dictionary()?;
    ["CFBundleVersion", "CFBundleShortVersionString"]
        .into_iter()
        .filter_map(|key| info.get(key)?.as_string())
        .map(str::trim)
        .find(|value| is_unity_version(value))
        .map(str::to_owned)
}

fn blender_version(path: &Path, timeout: Duration, probe: &Probe) -> Option<String> {
    let (status, stdout, _) = probe.run(path, &["--version"], timeout)?;
    if !status.success() {
        return None;
    }
    Some(
        stdout
            .lines()
            .find_map(|line| line.strip_prefix("Blender "))?
            .split_whitespace()
            .next()?
            .into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve_test(engine: Engine, path: &str) -> Result<EngineInstall, String> {
        resolve(engine, path, &Probe::default())
    }

    fn load(
        flags: Vec<EngineInstall>,
        state: &StateDir,
        detected: Vec<EngineInstall>,
    ) -> EngineSet {
        EngineSet::load(flags, state, detected, &Probe::default())
    }

    const UNITY_BINARY: &str = if cfg!(target_os = "windows") {
        "Editor/Unity.exe"
    } else if cfg!(target_os = "macos") {
        "Unity.app/Contents/MacOS/Unity"
    } else {
        "Editor/Unity"
    };

    const UNREAL_BINARY: &str = if cfg!(target_os = "windows") {
        "Engine/Binaries/Win64/UnrealEditor-Cmd.exe"
    } else if cfg!(target_os = "macos") {
        "Engine/Binaries/Mac/UnrealEditor.app/Contents/MacOS/UnrealEditor"
    } else {
        "Engine/Binaries/Linux/UnrealEditor-Cmd"
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            Self(env::temp_dir().join(format!("hosting-gpu-engines-{}", uuid::Uuid::new_v4())))
        }

        fn write(&self, relative: impl AsRef<Path>, contents: &str) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, contents).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn unreal_reports_build_version_and_falls_back_to_folder_or_launcher() {
        let fixture = Fixture::new();
        let binary = "Engine/Binaries/Win64/UnrealEditor-Cmd.exe";
        let built = fixture.write(Path::new("Epic Games/UE_5.3").join(binary), "");
        fixture.write(
            "Epic Games/UE_5.3/Engine/Build/Build.version",
            "\u{feff}{\"MajorVersion\":5,\"MinorVersion\":4,\"PatchVersion\":3}",
        );
        let fallback = fixture.write(Path::new("Epic Games/UE_5.5").join(binary), "");
        fixture.write("Epic Games/UE_5.5/Engine/Build/Build.version", "partial");
        fixture.write("Epic Games/UE_5.6/Engine/Build/Build.version", "{}");
        let custom = fixture.write(Path::new("Custom Editor").join(binary), "");

        let manifest = serde_json::json!({
            "InstallationList": [
                {"AppName": "UE_5.4", "InstallLocation": fixture.0.join("Epic Games/UE_5.3")},
                {"AppName": "UE_5.7", "InstallLocation": fixture.0.join("Custom Editor")},
                {"AppName": "Fortnite", "InstallLocation": fixture.0},
                {"AppName": "UE_5.8"},
            ]
        });
        let entries = launcher_entries(&format!("\u{feff}{manifest}"));
        assert_eq!(entries.len(), 2);
        assert!(launcher_entries("invalid JSON").is_empty());
        let default = fixture.0.join("Epic Games");
        let editors = unreal_installs(&default, "windows").chain(
            entries
                .iter()
                .filter_map(|(dir, version)| unreal_install(dir, "windows", version.as_deref())),
        );
        let installs = collect_installs(editors, [], &Probe::default());
        let found: Vec<_> = installs
            .iter()
            .map(|install| (install.version.as_str(), Path::new(&install.path)))
            .collect();
        assert_eq!(
            found,
            [
                ("5.4.3", built.as_path()),
                ("5.5", fallback.as_path()),
                ("5.7", custom.as_path()),
            ]
        );
    }

    #[test]
    fn unreal_files_and_folders_use_the_same_headless_executable() {
        let fixture = Fixture::new();
        for (os, platform, suffix) in [("windows", "Win64", ".exe"), ("linux", "Linux", "")] {
            let root = fixture.0.join(platform);
            let binaries = root.join("Engine").join("Binaries").join(platform);
            let gui = fixture.write(binaries.join(format!("UnrealEditor{suffix}")), "");
            let resolve = |path: &Path| executable_path(Engine::Unreal, path, os);
            assert_eq!(resolve(&root), Some(gui.clone()), "{os} source build");
            let cmd = fixture.write(binaries.join(format!("UnrealEditor-Cmd{suffix}")), "");
            for input in [&root, &binaries, &gui, &cmd] {
                assert_eq!(resolve(input), Some(cmd.clone()), "{input:?}");
            }
            for name in [
                "UnrealEditor-Core.dll",
                "UnrealEditor.target",
                "UnrealEditor-Cmd.dll",
            ] {
                assert!(resolve(&fixture.write(binaries.join(name), "")).is_none());
            }
        }
    }

    #[test]
    fn dot_app_bundles_resolve_from_the_bundle_and_its_parent() {
        let fixture = Fixture::new();
        for (engine, name) in [
            (Engine::Blender, "Blender"),
            (Engine::Unity, "Unity"),
            (Engine::Unreal, "UnrealEditor"),
        ] {
            let bundle = fixture.0.join(format!("{name}.app"));
            let mut exe = fixture.write(bundle_binary(&bundle, name), "");
            let assert_paths = |exe: &Path| {
                for input in [fixture.0.as_path(), bundle.as_path(), exe] {
                    assert_eq!(
                        executable_path(engine, input, "macos").as_deref(),
                        Some(exe)
                    );
                    #[cfg(target_os = "macos")]
                    assert_eq!(executable(engine, input), exe);
                }
            };
            assert_paths(&exe);
            if engine == Engine::Unreal {
                let gui = exe;
                exe = fixture.write(bundle_binary(&bundle, "UnrealEditor-Cmd"), "");
                assert_paths(&exe);
                assert_eq!(executable_path(engine, &gui, "macos"), Some(exe));
            }
        }
    }

    #[test]
    fn unity_version_uses_the_nearest_version_folder_or_bundle_metadata() {
        let fixture = Fixture::new();
        let unity = unity_editor(&fixture, "01.Tools/2.0tb");
        assert_eq!(editor_version(Engine::Unity, &unity), None);
        let unity = unity_editor(&fixture, "2022.3.60f1c1");
        assert_eq!(
            editor_version(Engine::Unity, &unity).as_deref(),
            Some("2022.3.60f1c1")
        );
        let unity = unity_editor(&fixture, "6000.0.1f1/Share/2022.3.60p2");
        assert_eq!(
            editor_version(Engine::Unity, &unity).as_deref(),
            Some("2022.3.60p2")
        );

        let unity = fixture.write("Unity.app/Contents/MacOS/Unity", "");
        let plist_path = unity.parent().unwrap().parent().unwrap().join("Info.plist");
        let mut info = plist::Dictionary::new();
        info.insert("CFBundleVersion".into(), plist::Value::String("7".into()));
        info.insert(
            "CFBundleShortVersionString".into(),
            plist::Value::String("6000.2.15f1".into()),
        );
        plist::Value::Dictionary(info.clone())
            .to_file_binary(&plist_path)
            .unwrap();
        assert_eq!(
            editor_version(Engine::Unity, &unity).as_deref(),
            Some("6000.2.15f1")
        );

        info.remove("CFBundleShortVersionString");
        info.insert(
            "CFBundleVersion".into(),
            plist::Value::String("6000.2.15f2".into()),
        );
        plist::Value::Dictionary(info.clone())
            .to_file_xml(&plist_path)
            .unwrap();
        assert_eq!(
            editor_version(Engine::Unity, &unity).as_deref(),
            Some("6000.2.15f2")
        );

        // A bundle with no Unity-looking version falls through rather than reporting "7".
        info.insert("CFBundleVersion".into(), plist::Value::String("7".into()));
        plist::Value::Dictionary(info)
            .to_file_xml(&plist_path)
            .unwrap();
        assert_ne!(editor_version(Engine::Unity, &unity).as_deref(), Some("7"));
    }

    #[test]
    fn unreal_gui_and_headless_paths_dedupe_and_remove_by_folder() {
        let fixture = Fixture::new();
        let root = fixture.0.join("UE_5.4");
        let binaries = root.join(UNREAL_BINARY);
        let cmd = fixture.write(
            binaries.with_file_name(executable_name("UnrealEditor-Cmd", env::consts::OS)),
            "",
        );
        let gui = fixture.write(
            binaries.with_file_name(executable_name("UnrealEditor", env::consts::OS)),
            "",
        );
        let install = resolve_test(Engine::Unreal, gui.to_str().unwrap()).unwrap();
        assert_eq!(Path::new(&install.path), cmd);

        let state = state(&fixture);
        let detected = unreal_install(&root, env::consts::OS, None).unwrap();
        let mut set = load(vec![], &state, vec![detected]);
        assert!(
            set.add(&state, install.clone(), None)
                .unwrap_err()
                .contains("already listed")
        );
        let mut set = load(vec![], &state, vec![]);
        set.add(&state, install.clone(), None).unwrap();
        assert_eq!(set.remove(&state, root.to_str().unwrap()).unwrap(), install);
        assert!(set.list().is_empty());
    }

    #[test]
    fn unity_reports_every_complete_hub_editor_and_honors_explicit_override() {
        let fixture = Fixture::new();
        let default = fixture.0.join("Unity/Hub/Editor");
        let custom = fixture.0.join("Custom Editors");
        let first = fixture.write(default.join("6000.0.1f1").join(UNITY_BINARY), "");
        let second = fixture.write(custom.join("2022.3.60f1").join(UNITY_BINARY), "");
        fixture.write(custom.join("6000.1.0f1/incomplete"), "");

        let config = serde_json::to_string(&custom).unwrap();
        let custom = unity_hub_path(&config).unwrap();
        assert!(unity_hub_path("\"\"").is_none());
        assert!(unity_hub_path("invalid JSON").is_none());

        let override_path = default.join("6000.0.1f1");
        let cli = EngineInstall {
            engine: Engine::Unity,
            version: "6000.0.1f1-custom".into(),
            path: override_path.to_str().unwrap().into(),
            source: EngineSource::Flag,
        };
        let detected = collect_installs(
            unity_installs(&default).chain(unity_installs(&custom)),
            [],
            &Probe::default(),
        );
        let set = EngineSet {
            flags: vec![cli.clone()],
            custom: vec![],
            detected,
        };
        assert_eq!(
            set.list(),
            [
                cli,
                EngineInstall {
                    engine: Engine::Unity,
                    version: "2022.3.60f1".into(),
                    path: second.to_str().unwrap().into(),
                    source: EngineSource::Detected,
                },
            ]
        );
        assert_eq!(executable(Engine::Unity, &override_path), first);
    }

    #[cfg(unix)]
    #[test]
    fn blender_probes_distinct_paths_and_keeps_the_first_alias() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let fixture = Fixture::new();
        let first = fixture.write("Blender 5.3/blender", "#!/bin/sh\necho 'Blender 5.3.0'\n");
        let second = fixture.write("Blender 4.5/blender", "#!/bin/sh\necho 'Blender 4.5.0'\n");
        for path in [&first, &second] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let alias = fixture.0.join("blender");
        symlink(&first, &alias).unwrap();

        let installs = collect_installs([], [alias.clone(), first, second], &Probe::default());
        let found: Vec<_> = installs
            .iter()
            .map(|install| install.version.as_str())
            .collect();
        assert_eq!(found, ["5.3.0", "4.5.0"]);
        assert_eq!(Path::new(&installs[0].path), alias);
    }

    fn state(fixture: &Fixture) -> StateDir {
        StateDir::new(fixture.0.join("state")).unwrap()
    }

    fn unity_editor(fixture: &Fixture, version: &str) -> PathBuf {
        fixture.write(Path::new("Editors").join(version).join(UNITY_BINARY), "")
    }

    #[test]
    fn flags_beat_custom_which_beat_detected_and_only_custom_can_be_removed() {
        let fixture = Fixture::new();
        let flagged = unity_editor(&fixture, "6000.0.1f1");
        let detected = unity_editor(&fixture, "2022.3.60f1");
        let added = fixture.write(Path::new("Other/6000.1.0f1").join(UNITY_BINARY), "");
        let state = state(&fixture);
        let flag = EngineInstall {
            engine: Engine::Unity,
            version: "6000.0".into(),
            path: flagged.to_str().unwrap().into(),
            source: EngineSource::Flag,
        };
        let mut set = load(
            vec![flag.clone()],
            &state,
            unity_installs(&fixture.0.join("Editors")).collect(),
        );
        let sources = |set: &EngineSet| -> Vec<_> {
            set.list()
                .into_iter()
                .map(|e| (e.version, e.source))
                .collect()
        };
        assert_eq!(
            sources(&set),
            [
                ("6000.0".into(), EngineSource::Flag),
                ("2022.3.60f1".into(), EngineSource::Detected),
            ]
        );

        for taken in [&flagged, &detected] {
            let install = resolve_test(Engine::Unity, taken.to_str().unwrap()).unwrap();
            assert!(set.add(&state, install, None).is_err());
        }
        let install = resolve_test(Engine::Unity, added.to_str().unwrap()).unwrap();
        set.add(&state, install.clone(), None).unwrap();
        set.add(&state, install, None).unwrap();
        let after_add = sources(&set);
        assert_eq!(
            after_add,
            [
                ("6000.0".into(), EngineSource::Flag),
                ("6000.1.0f1".into(), EngineSource::Custom),
                ("2022.3.60f1".into(), EngineSource::Detected),
            ]
        );

        let reloaded = load(
            vec![flag],
            &state,
            unity_installs(&fixture.0.join("Editors")).collect(),
        );
        assert_eq!(sources(&reloaded), after_add, "custom engines persist");

        assert!(set.remove(&state, flagged.to_str().unwrap()).is_err());
        assert!(set.remove(&state, detected.to_str().unwrap()).is_err());
        let removed = set
            .remove(
                &state,
                &format!("\"{}\"", fixture.0.join("Other/6000.1.0f1").display()),
            )
            .unwrap();
        assert_eq!(removed.version, "6000.1.0f1");
        assert_eq!(
            sources(&set),
            [
                ("6000.0".into(), EngineSource::Flag),
                ("2022.3.60f1".into(), EngineSource::Detected),
            ]
        );
        assert_eq!(state.saved_engines().unwrap(), []);
    }

    #[test]
    fn resolve_finds_editors_inside_their_folders_and_reads_their_versions() {
        let fixture = Fixture::new();
        let unity = unity_editor(&fixture, "6000.0.1f1");
        let version_dir = fixture.0.join("Editors/6000.0.1f1");
        for given in [
            version_dir.clone(),
            unity.parent().unwrap().to_owned(),
            unity.clone(),
        ] {
            let quoted = format!("  \"{}\" ", given.display());
            let install = resolve_test(Engine::Unity, &quoted).unwrap();
            assert_eq!(Path::new(&install.path), unity);
            assert_eq!(
                (install.version.as_str(), install.source),
                ("6000.0.1f1", EngineSource::Custom)
            );
        }

        let unreal = fixture.write(Path::new("Engines/MyBuild").join(UNREAL_BINARY), "");
        fixture.write(
            "Engines/MyBuild/Engine/Build/Build.version",
            "{\"MajorVersion\":5,\"MinorVersion\":6}",
        );
        let install = resolve_test(
            Engine::Unreal,
            fixture.0.join("Engines/MyBuild").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(Path::new(&install.path), unreal);
        assert_eq!(install.version, "5.6");

        let unknown = fixture.write(Path::new("Elsewhere").join(UNITY_BINARY), "");
        assert_eq!(
            resolve_test(Engine::Unity, unknown.to_str().unwrap())
                .unwrap()
                .version,
            "unknown"
        );
    }

    #[test]
    fn a_version_override_is_persisted_and_can_be_cleared() {
        let fixture = Fixture::new();
        let unity = unity_editor(&fixture, "01.Tools");
        let state = state(&fixture);
        let mut set = load(vec![], &state, vec![]);
        let install = resolve_test(Engine::Unity, unity.to_str().unwrap()).unwrap();
        assert_eq!(install.version, "unknown");
        let added = set
            .add(&state, install.clone(), Some(" 6000.2.15f1 ".into()))
            .unwrap();
        assert_eq!(added.version, "6000.2.15f1");
        assert_eq!(
            state.saved_engines().unwrap()[0].version.as_deref(),
            Some("6000.2.15f1")
        );
        assert_eq!(load(vec![], &state, vec![]).list(), [added]);

        set.add(&state, install.clone(), Some(" ".into())).unwrap();
        assert_eq!(state.saved_engines().unwrap()[0].version, None);
        assert_eq!(load(vec![], &state, vec![]).list(), [install]);
    }

    #[test]
    fn resolve_explains_paths_that_are_not_the_engine() {
        let fixture = Fixture::new();
        let notes = fixture.write("notes.txt", "hello");
        let missing = fixture.0.join("missing/blender");
        let cases = [
            (Engine::Blender, String::new(), "Enter the path"),
            (Engine::Blender, "blender".into(), "full path"),
            (
                Engine::Blender,
                missing.display().to_string(),
                "Nothing exists",
            ),
            (
                Engine::Unity,
                notes.display().to_string(),
                "not the Unity editor",
            ),
            (
                Engine::Unreal,
                fixture.0.display().to_string(),
                "doesn't hold the Unreal",
            ),
            (
                Engine::Blender,
                notes.display().to_string(),
                "didn't answer --version",
            ),
        ];
        for (engine, path, expected) in cases {
            let error = resolve_test(engine, &path).unwrap_err();
            assert!(error.contains(expected), "{path:?}: {error}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn resolve_probes_blender_in_its_install_folder() {
        use std::os::unix::fs::PermissionsExt;

        let fixture = Fixture::new();
        let blender = fixture.write(
            "Blender 4.5/blender",
            "#!/bin/sh\necho 'Blender 4.5.3 LTS'\n",
        );
        fs::set_permissions(&blender, fs::Permissions::from_mode(0o755)).unwrap();
        let install = resolve_test(
            Engine::Blender,
            fixture.0.join("Blender 4.5").to_str().unwrap(),
        )
        .unwrap();
        assert_eq!(Path::new(&install.path), blender);
        assert_eq!(install.version, "4.5.3");
    }
}
