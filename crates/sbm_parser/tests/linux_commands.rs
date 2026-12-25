//! The status commands of `commands::LINUX`, run by `sh` over a made-up
//! `/sys` and `/proc`. They run on every poll of a server, so what they start
//! there counts as much as what they print.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use sbm_parser::script::{ScriptOptions, build_script, parse_script_output};
use sbm_parser::{SystemType, commands, common, linux};

fn cmd(key: &str) -> &'static str {
    commands::LINUX.iter().find(|c| c.key == key).expect("a command for the key").cmd
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// What `script` prints with `root` in place of `/`, and `path` as its `PATH`.
fn run(root: &Path, script: &str, path: &str) -> String {
    let root = root.display();
    let script = script.replace("/sys/", &format!("{root}/sys/")).replace("/proc/", &format!("{root}/proc/"));
    let out = Command::new("/bin/sh").args(["-c", &script]).env("PATH", path).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    String::from_utf8(out.stdout).unwrap()
}

/// No `PATH`: the shell's own `read` and `printf` are all it takes.
const NO_PROGRAMS: &str = "/nonexistent";

fn sensors(root: &Path) -> (String, String) {
    let both = format!("{}; echo ---; {}", cmd(commands::TEMP_TYPE), cmd(commands::TEMP_VAL));
    let out = run(root, &both, NO_PROGRAMS);
    let (names, values) = out.split_once("---\n").unwrap();
    (names.to_string(), values.to_string())
}

#[test]
fn each_sensor_is_read_by_the_shell_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "sys/class/thermal/thermal_zone0/type", "acpitz\n");
    write(root, "sys/class/thermal/thermal_zone0/temp", "27800\n");
    write(root, "sys/class/hwmon/hwmon0/name", "k10temp\n");
    write(root, "sys/class/hwmon/hwmon0/temp1_input", "66125\n");
    // A name with a space in it, and a file with no newline at its end.
    write(root, "sys/class/hwmon/hwmon1/name", "Core Sensor\n");
    write(root, "sys/class/hwmon/hwmon1/temp1_input", "-5000");
    // On neither list: no reading, a blank one, no name, not a number.
    write(root, "sys/class/hwmon/hwmon2/name", "fan\n");
    write(root, "sys/class/hwmon/hwmon3/name", "blank\n");
    write(root, "sys/class/hwmon/hwmon3/temp1_input", " \n");
    write(root, "sys/class/hwmon/hwmon4/name", "\n");
    write(root, "sys/class/hwmon/hwmon4/temp1_input", "1000\n");
    write(root, "sys/class/hwmon/hwmon5/name", "words\n");
    write(root, "sys/class/hwmon/hwmon5/temp1_input", "not a number\n");
    // Carriage-return-only name must be rejected just like `parse_temps` trims it.
    write(root, "sys/class/hwmon/hwmon6/name", "\r\n");
    write(root, "sys/class/hwmon/hwmon6/temp1_input", "42000\n");

    let (names, values) = sensors(root);
    assert_eq!(names, "acpitz\nk10temp\nCore Sensor\n");
    assert_eq!(values, "27800\n66125\n-5000\n");
    let temps = linux::parse_temps(&names, &values, 1000.0);
    assert_eq!(temps.0["k10temp"], 66.125);
    assert_eq!(temps.0["Core Sensor"], -5.0);
}

#[test]
fn a_machine_without_sensors_prints_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(sensors(dir.path()), (String::new(), String::new()));
    // Nor does the second command without the first, which a user can disable.
    assert_eq!(run(dir.path(), cmd(commands::TEMP_VAL), NO_PROGRAMS), "");
}

#[test]
fn link_speeds_are_read_by_the_shell_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "sys/class/net/eth0/speed", "2500\n");
    write(root, "sys/class/net/vmbr0/speed", "-1\n");
    std::fs::create_dir_all(root.join("sys/class/net/lo")).unwrap();
    // A file among the interfaces, which the bonding driver puts there.
    write(root, "sys/class/net/bonding_masters", "bond0\n");

    let (_, speeds) = cmd(commands::NET).split_once(';').unwrap();
    assert_eq!(run(root, speeds, NO_PROGRAMS), format!("{}\neth0 2500\n", common::LINK_SPEED_MARKER));
}

#[test]
fn sockets_are_counted_without_ipv6() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "proc/net/snmp", "Tcp: 1 200 120000 -1 7 0 3 5 0 0\n");
    let line = |i: usize, st: &str| format!("   {i}: 0100007F:0EBA 0100007F:9999 {st} 00000000:00000000 00:00000000 00000000\n");
    let mut tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt\n".to_string();
    for (i, st) in ["0A", "01", "01", "06", "08"].iter().enumerate() {
        tcp.push_str(&line(i, st));
    }
    write(root, "proc/net/tcp", &tcp);

    let path = std::env::var("PATH").unwrap();
    let out = run(root, cmd(commands::CONN), &path);
    let count = |name: &str, n: u64| (name.to_string(), n);
    assert_eq!(
        common::parse_tcp_states(&out),
        [count("ESTAB", 2), count("LISTEN", 1), count("TIME_WAIT", 1), count("CLOSE_WAIT", 1)],
    );
}

/// `uname -a` prints the host's name too, and a gateway may well be called
/// `openBSD-gw`.
#[test]
fn a_linux_host_named_after_a_bsd_is_linux() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let script = root.join("status.sh");
    std::fs::write(&script, build_script(SystemType::Linux, &ScriptOptions::default())).unwrap();
    let uname = root.join("bin/uname");
    let path = format!("{}:{}", root.join("bin").display(), std::env::var("PATH").unwrap());

    let echo = |kernel: &str| {
        write(
            root,
            "bin/uname",
            &format!("#!/bin/sh\ncase \"$1\" in ''|-s) echo {kernel} ;; *) echo '{kernel} openBSD-gw 6.8.12 x86_64' ;; esac\n"),
        );
        std::fs::set_permissions(&uname, std::fs::Permissions::from_mode(0o755)).unwrap();
        let out = Command::new("sh").arg(&script).arg("-e").env("PATH", &path).env("HOME", root).output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    // `ip`, the extended function's one command, is `ip` on Linux and
    // `ifconfig` alone on a BSD.
    write(root, "bin/ip", "#!/bin/sh\necho linux-branch\n");
    write(root, "bin/ifconfig", "#!/bin/sh\necho bsd-branch\n");
    for name in ["ip", "ifconfig"] {
        std::fs::set_permissions(root.join("bin").join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(parse_script_output(&echo("Linux"))[commands::IP].trim(), "linux-branch");
    for kernel in ["FreeBSD", "OpenBSD", "Darwin", "DragonFly"] {
        assert_eq!(parse_script_output(&echo(kernel))[commands::IP].trim(), "bsd-branch", "{kernel}");
    }
}
