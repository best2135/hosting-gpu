//! Finds installed engines and preserves explicit overrides.

use std::{
    collections::HashSet,
    env, fs,
    path::{self, Path, PathBuf},
};

use protocol::{Engine, EngineInstall};
use serde_json::Value;

use crate::hardware::{PROBE_TIMEOUT, run_command_with_timeout};

const UNREAL_BINARY: &str = if cfg!(target_os = "windows") {
    "Engine/Binaries/Win64/UnrealEditor-Cmd.exe"
} else if cfg!(target_os = "macos") {
    "Engine/Binaries/Mac/UnrealEditor.app/Contents/MacOS/UnrealEditor"
} else {
    "Engine/Binaries/Linux/UnrealEditor-Cmd"
};

const UNITY_BINARY: &str = if cfg!(target_os = "windows") {
    "Editor/Unity.exe"
} else if cfg!(target_os = "macos") {
    "Unity.app/Contents/MacOS/Unity"
} else {
    "Editor/Unity"
};

pub(crate) fn detect(cli: &[EngineInstall]) -> Vec<EngineInstall> {
    let (standard_blender, editors) = standard_installs();
    let blender_name = format!("blender{}", env::consts::EXE_SUFFIX);
    let path = env::var_os("PATH");
    let blender = path
        .iter()
        .flat_map(env::split_paths)
        .map(|dir| dir.join(&blender_name))
        .chain(standard_blender);
    collect_installs(cli, editors, blender)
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
                editors.extend(unreal_installs(&root.join("Epic Games"), UNREAL_BINARY));
                editors.extend(unity_installs(&root.join("Unity/Hub/Editor"), UNITY_BINARY));
            }
            if let Some(root) = env::var_os("ProgramFiles(x86)").map(PathBuf::from) {
                blender.push(root.join("Steam/steamapps/common/Blender/blender.exe"));
            }
            if let Some(root) = env::var_os("ProgramData").map(PathBuf::from)
                && let Ok(contents) =
                    fs::read_to_string(root.join("Epic/UnrealEngineLauncher/LauncherInstalled.dat"))
            {
                editors.extend(
                    launcher_entries(&contents)
                        .into_iter()
                        .filter_map(|(dir, app)| {
                            unreal_install(&dir, UNREAL_BINARY, app.as_deref())
                        }),
                );
            }
            if let Some(root) = env::var_os("APPDATA").map(PathBuf::from)
                && let Ok(contents) =
                    fs::read_to_string(root.join("UnityHub/secondaryInstallPath.json"))
                && let Some(dir) = unity_hub_path(&contents)
            {
                editors.extend(unity_installs(&dir, UNITY_BINARY));
            }
        }
        "macos" => {
            let bundle = "Applications/Blender.app/Contents/MacOS/Blender";
            blender.push(Path::new("/").join(bundle));
            if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
                blender.push(home.join(bundle));
            }
            editors.extend(unreal_installs(
                Path::new("/Users/Shared/Epic Games"),
                UNREAL_BINARY,
            ));
            editors.extend(unity_installs(
                Path::new("/Applications/Unity/Hub/Editor"),
                UNITY_BINARY,
            ));
        }
        "linux" => {
            blender.push(PathBuf::from("/snap/bin/blender"));
            if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
                editors.extend(unity_installs(&home.join("Unity/Hub/Editor"), UNITY_BINARY));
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
    Some(format!("{major}.{minor}"))
}

fn major_minor(version: &str) -> Option<String> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    Some(format!("{major}.{minor}"))
}

fn unreal_install(
    root: &Path,
    binary: &str,
    launcher_version: Option<&str>,
) -> Option<EngineInstall> {
    let path = root.join(binary);
    if !path.is_file() {
        return None;
    }
    let version = fs::read_to_string(root.join("Engine/Build/Build.version"))
        .ok()
        .and_then(|contents| build_version(&contents))
        .or_else(|| major_minor(root.file_name()?.to_str()?.strip_prefix("UE_")?))
        .or_else(|| launcher_version.map(str::to_owned))?;
    Some(EngineInstall {
        engine: Engine::Unreal,
        version,
        path: path.to_str()?.into(),
    })
}

fn unreal_installs(root: &Path, binary: &str) -> impl Iterator<Item = EngineInstall> {
    child_dirs(root, "UE_")
        .into_iter()
        .filter_map(move |dir| unreal_install(&dir, binary, None))
}

fn unity_installs(root: &Path, binary: &str) -> impl Iterator<Item = EngineInstall> {
    child_dirs(root, "").into_iter().filter_map(move |dir| {
        let path = dir.join(binary);
        if !path.is_file() {
            return None;
        }
        Some(EngineInstall {
            engine: Engine::Unity,
            version: dir.file_name()?.to_str()?.into(),
            path: path.to_str()?.into(),
        })
    })
}

pub(crate) fn executable(engine: Engine, path: &Path) -> PathBuf {
    let binary = match engine {
        Engine::Unreal => UNREAL_BINARY,
        Engine::Unity => UNITY_BINARY,
        Engine::Blender => return path.to_owned(),
    };
    if !path.is_dir() {
        return path.to_owned();
    }
    let nested = path.join(binary);
    let direct = path.join(binary.rsplit('/').next().unwrap());
    if !nested.is_file() && direct.is_file() {
        return direct;
    }
    nested
}

fn path_key(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|_| path::absolute(path))
        .unwrap_or_else(|_| path.to_owned())
}

fn collect_installs(
    cli: &[EngineInstall],
    editors: impl IntoIterator<Item = EngineInstall>,
    blender: impl IntoIterator<Item = PathBuf>,
) -> Vec<EngineInstall> {
    let mut seen = HashSet::new();
    let mut installs: Vec<_> = cli
        .iter()
        .cloned()
        .chain(editors)
        .filter(|install| {
            seen.insert(path_key(&executable(
                install.engine,
                Path::new(&install.path),
            )))
        })
        .collect();
    for path in blender {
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
        if let Some(version) = blender_version(&path) {
            seen.insert(key);
            installs.push(EngineInstall {
                engine: Engine::Blender,
                version,
                path: launch_path.into(),
            });
        }
    }
    installs
}

fn blender_version(path: &Path) -> Option<String> {
    let (status, stdout, _) = run_command_with_timeout(path, &["--version"], PROBE_TIMEOUT)?;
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
        let editors = unreal_installs(&default, binary).chain(
            entries
                .iter()
                .filter_map(|(dir, version)| unreal_install(dir, binary, version.as_deref())),
        );
        let installs = collect_installs(&[], editors, []);
        let found: Vec<_> = installs
            .iter()
            .map(|install| (install.version.as_str(), Path::new(&install.path)))
            .collect();
        assert_eq!(
            found,
            [
                ("5.4", built.as_path()),
                ("5.5", fallback.as_path()),
                ("5.7", custom.as_path()),
            ]
        );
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
        };
        let installs = collect_installs(
            std::slice::from_ref(&cli),
            unity_installs(&default, UNITY_BINARY).chain(unity_installs(&custom, UNITY_BINARY)),
            [],
        );
        assert_eq!(
            installs,
            [
                cli,
                EngineInstall {
                    engine: Engine::Unity,
                    version: "2022.3.60f1".into(),
                    path: second.to_str().unwrap().into(),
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

        let installs = collect_installs(&[], [], [alias.clone(), first, second]);
        let found: Vec<_> = installs
            .iter()
            .map(|install| install.version.as_str())
            .collect();
        assert_eq!(found, ["5.3.0", "4.5.0"]);
        assert_eq!(Path::new(&installs[0].path), alias);
    }
}
