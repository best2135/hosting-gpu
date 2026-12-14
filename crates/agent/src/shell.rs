//! Finds the interpreters for script jobs. On Windows, POSIX jobs look for
//! Git for Windows, and PowerShell jobs use Windows PowerShell.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

pub(crate) const MISSING_SHELL: &str = "this Windows host has no sh to run scripts: \
    the host owner should install Git for Windows (https://git-scm.com/download/win), \
    which provides sh.exe. The agent finds it on the next task, without a restart.";

/// The shell for `sh -c <script>`, or `None` on a Windows host without one.
pub(crate) fn script_shell() -> Option<PathBuf> {
    if cfg!(windows) {
        find_windows_shell(|name| std::env::var_os(name), |path| path.is_file())
    } else {
        Some(PathBuf::from("sh"))
    }
}

pub(crate) fn powershell() -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let path = PathBuf::from(std::env::var_os("SystemRoot")?)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    (path.is_absolute() && path.is_file()).then_some(path)
}

pub(crate) fn powershell_args(script: &str) -> Vec<OsString> {
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    // Windows PowerShell accepts UTF-16LE here. Encoding avoids Windows
    // command-line parsing of quotes, newlines, and PowerShell syntax.
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-EncodedCommand",
        &STANDARD.encode(bytes),
    ]
    .into_iter()
    .map(OsString::from)
    .collect()
}

/// `sh` on PATH first, then Git for Windows where its installers put it, then
/// a `bash` on PATH that is not WSL's launcher, which would run the script in
/// Linux with Windows paths.
fn find_windows_shell(
    var: impl Fn(&str) -> Option<OsString>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let path_dirs: Vec<PathBuf> = var("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    let on_path = path_dirs.iter().map(|dir| dir.join("sh.exe"));

    let git_roots = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(|name| var(name).map(|dir| PathBuf::from(dir).join("Git")))
        .chain(var("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Programs").join("Git")));
    let git = git_roots.flat_map(|root| {
        [
            root.join("bin").join("sh.exe"),
            root.join("usr").join("bin").join("sh.exe"),
        ]
    });

    // Windows paths ignore case.
    let lower = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    let wsl_dirs: Vec<PathBuf> = [
        var("SystemRoot").map(PathBuf::from),
        var("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Microsoft").join("WindowsApps")),
    ]
    .into_iter()
    .flatten()
    .map(|dir| lower(&dir))
    .collect();
    let bash = path_dirs
        .iter()
        .filter(|dir| !wsl_dirs.iter().any(|wsl| lower(dir).starts_with(wsl)))
        .map(|dir| dir.join("bash.exe"));

    on_path.chain(git).chain(bash).find(|path| is_file(path))
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    fn find(vars: &[(&str, OsString)], files: &[PathBuf]) -> Option<PathBuf> {
        let vars: HashMap<&str, OsString> = vars.iter().cloned().collect();
        let files: HashSet<&PathBuf> = files.iter().collect();
        find_windows_shell(
            |name| vars.get(name).cloned(),
            |path| files.contains(&path.to_path_buf()),
        )
    }

    fn dir(path: &str) -> PathBuf {
        PathBuf::from(path)
    }

    fn path_var(dirs: &[PathBuf]) -> OsString {
        std::env::join_paths(dirs).unwrap()
    }

    #[test]
    fn prefers_sh_on_path_over_git_installs() {
        let tools = dir("tools");
        let program_files = dir("Program Files");
        let git_sh = program_files.join("Git").join("bin").join("sh.exe");
        let vars = [
            ("PATH", path_var(&[dir("empty"), tools.clone()])),
            ("ProgramFiles", program_files.into_os_string()),
        ];
        assert_eq!(
            find(&vars, &[tools.join("sh.exe"), git_sh.clone()]),
            Some(tools.join("sh.exe"))
        );
        assert_eq!(find(&vars, std::slice::from_ref(&git_sh)), Some(git_sh));
    }

    #[test]
    fn finds_git_for_windows_at_each_install_location() {
        let installs = [
            ("ProgramFiles", dir("Program Files"), &["Git", "bin"][..]),
            ("ProgramW6432", dir("Program Files"), &["Git", "usr", "bin"]),
            (
                "ProgramFiles(x86)",
                dir("Program Files (x86)"),
                &["Git", "bin"],
            ),
            ("LOCALAPPDATA", dir("Local"), &["Programs", "Git", "bin"]),
        ];
        for (var, root, parts) in installs {
            let sh = parts
                .iter()
                .fold(root.clone(), |path, part| path.join(part))
                .join("sh.exe");
            let vars = [(var, root.into_os_string())];
            assert_eq!(find(&vars, std::slice::from_ref(&sh)), Some(sh));
        }
    }

    #[test]
    fn takes_bash_on_path_but_not_the_wsl_launcher() {
        let system32 = dir("Windows").join("System32");
        let windows_apps = dir("Local").join("Microsoft").join("WindowsApps");
        let msys = dir("msys64").join("usr").join("bin");
        let wsl = [system32.join("bash.exe"), windows_apps.join("bash.exe")];
        let vars = [
            ("PATH", path_var(&[system32, windows_apps, msys.clone()])),
            ("SystemRoot", dir("Windows").into_os_string()),
            ("LOCALAPPDATA", dir("Local").into_os_string()),
        ];
        assert_eq!(find(&vars, &wsl), None);
        let mut files = wsl.to_vec();
        files.push(msys.join("bash.exe"));
        assert_eq!(find(&vars, &files), Some(msys.join("bash.exe")));
    }

    #[test]
    fn finds_nothing_without_a_shell() {
        assert_eq!(find(&[], &[]), None);
        let vars = [("PATH", path_var(&[dir("bin")]))];
        assert_eq!(find(&vars, &[dir("bin").join("cmd.exe")]), None);
    }
}
