//! `install.sh` as an ordinary account runs it, with a package and stand-ins
//! for what it calls: no service of the machine is touched.
#![cfg(target_os = "linux")]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Machine {
    dir: tempfile::TempDir,
}

impl Machine {
    /// `None` where the script would not take the path under test: without
    /// systemd, or as root.
    fn new() -> Option<Self> {
        if !Path::new("/run/systemd/system").is_dir() || unsafe { libc::geteuid() } == 0 {
            eprintln!("skipped: needs systemd and an ordinary account");
            return None;
        }
        let machine = Self { dir: tempfile::tempdir().unwrap() };
        for tool in ["systemctl", "loginctl"] {
            machine.stand_in(tool, "exit 0");
        }
        Some(machine)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Puts a `tool` before the machine's own.
    fn stand_in(&self, tool: &str, script: &str) {
        executable(&self.path("bin").join(tool), &format!("#!/bin/sh\n{script}\n"));
    }

    /// A package whose agent says `version`, or `script` instead.
    fn package(&self, version: &str, script: Option<&str>) {
        let pkg = self.path("pkg");
        let agent = format!("#!/bin/sh\n# {version}\n{}\n", script.unwrap_or("exit 0"));
        executable(&pkg.join("server_box_monitor"), &agent);
        for (file, content) in [
            ("frontend/dist/index.html", version),
            ("migrations/1.sql", version),
            ("plugins/demo.fsba", version),
            ("config.example.toml", version),
            (".env.example", "JWT_SECRET=change-me\nHOST=0.0.0.0\n"),
        ] {
            let file = pkg.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
    }

    fn run(&self, command: &str, env: &[(&str, &str)]) -> Output {
        let path = format!("{}:{}", self.path("bin").display(), std::env::var("PATH").unwrap());
        Command::new("sh")
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"))
            .arg(command)
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env("HOME", self.path("home"))
            .env("PATH", path)
            .env("SBM_INSTALL_PKG", self.path("pkg"))
            .envs(env.iter().copied())
            .output()
            .unwrap()
    }

    fn installed(&self) -> PathBuf {
        self.path("home/.local/share/server-box-monitor")
    }
}

fn executable(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_in_path(tool: &str) -> PathBuf {
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = dir.join(tool);
        if candidate.is_file() {
            return candidate;
        }
    }
    panic!("could not locate `{tool}` on PATH");
}

/// Every file of an install, and what is in it.
fn files(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(files(&path));
        } else {
            out.push((path.clone(), fs::read_to_string(&path).unwrap()));
        }
    }
    out.sort();
    out
}

fn said(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

#[test]
fn an_upgrade_replaces_the_program_and_keeps_the_rest() {
    let Some(m) = Machine::new() else { return };
    m.package("one", None);
    let output = m.run("install", &[]);
    assert!(output.status.success(), "{}", said(&output));
    let dir = m.installed();
    let env = fs::read_to_string(dir.join(".env")).unwrap();
    let secret = env.lines().next().unwrap().strip_prefix("JWT_SECRET=").unwrap();
    assert_eq!(secret.len(), 64);
    assert_eq!(fs::metadata(dir.join(".env")).unwrap().permissions().mode() & 0o777, 0o600);
    fs::write(dir.join("monitor.db"), "history").unwrap();

    m.package("two", None);
    let output = m.run("upgrade", &[]);
    assert!(output.status.success(), "{}", said(&output));
    assert!(fs::read_to_string(dir.join("server_box_monitor")).unwrap().contains("# two"));
    assert_eq!(fs::read_to_string(dir.join("frontend/dist/index.html")).unwrap(), "two");
    assert_eq!(fs::read_to_string(dir.join("monitor.db")).unwrap(), "history");
    assert_eq!(fs::read_to_string(dir.join(".env")).unwrap(), env);
    assert_eq!(fs::read_to_string(dir.join("plugins/demo.fsba")).unwrap(), "two");
    let mut left: Vec<_> =
        fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(
        left,
        [".env", ".env.example", "config.example.toml", "frontend", "migrations", "monitor.db", "plugins", "server_box_monitor"]
    );
}

#[test]
fn an_upgrade_that_cannot_be_completed_changes_nothing() {
    let Some(m) = Machine::new() else { return };
    m.package("one", None);
    assert!(m.run("install", &[]).status.success());
    let before = files(&m.installed());

    // A disk that fills up part of the way.
    m.package("two", None);
    let real_cp = find_in_path("cp");
    m.stand_in(
        "cp",
        &format!(
            r#"for to; do :; done
case "$to" in
    */.new)
        mkdir -p "$to"
        head -c 5 "$2/server_box_monitor" > "$to/server_box_monitor"
        echo "cp: error writing '$to/server_box_monitor': No space left on device" >&2
        exit 1 ;;
esac
exec '{}' "$@""#,
            real_cp.display()
        ),
    );
    let output = m.run("upgrade", &[]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert!(!said(&output).contains("Upgrade success"));
    assert_eq!(files(&m.installed()), before);
    fs::remove_file(m.path("bin/cp")).unwrap();

    // One for another machine.
    m.package("two", Some("exit 126"));
    let output = m.run("upgrade", &[]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert_eq!(files(&m.installed()), before);

    // Corrupt tarball package leaves the existing installation untouched.
    let bad_tar = m.path("bad.tar.gz");
    fs::write(&bad_tar, b"not a valid gzip tarball").unwrap();
    let output = m.run("upgrade", &[("SBM_INSTALL_PKG", bad_tar.to_str().unwrap())]);
    assert_eq!(output.status.code(), Some(1), "{}", said(&output));
    assert_eq!(files(&m.installed()), before);
}

#[test]
fn an_agent_that_ends_at_once_is_no_success() {
    let Some(m) = Machine::new() else { return };
    m.package("one", None);
    assert!(m.run("install", &[]).status.success());
    m.stand_in("systemctl", r#"case " $* " in *" is-active "*) exit 3 ;; esac"#);
    let output = m.run("upgrade", &[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(said(&output).contains("journalctl --user"), "{}", said(&output));
    assert!(!said(&output).contains("Upgrade success"));
}

/// As the panel's update runs: by the service manager, without what a login
/// shell sets.
#[test]
fn an_upgrade_finds_the_agent_where_its_unit_says() {
    let Some(m) = Machine::new() else { return };
    let data = m.path("data");
    m.package("one", None);
    assert!(m.run("install", &[("XDG_DATA_HOME", data.to_str().unwrap())]).status.success());

    m.package("two", None);
    let output = m.run("upgrade", &[]);
    assert!(output.status.success(), "{}", said(&output));
    let agent = data.join("server-box-monitor/server_box_monitor");
    assert!(fs::read_to_string(agent).unwrap().contains("# two"));
    assert!(!m.installed().exists(), "no second agent");
}
