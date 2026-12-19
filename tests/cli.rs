use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

const BINARY: &str = env!("CARGO_BIN_EXE_vis-virt-net");
// A concurrent fork can briefly hold a copied executable open for writing.
static EXECUTABLES: Mutex<()> = Mutex::new(());

struct Sandbox(PathBuf);

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let counter = NEXT.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("vis-virt-net-cli-{}-{counter}", std::process::id()));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        Self(path)
    }

    fn stage_binary(&self) -> PathBuf {
        let path = self.0.join("vis-virt-net");
        let _guard = EXECUTABLES.lock().unwrap();
        fs::copy(BINARY, &path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn stage_sudo(&self, script: &str) {
        let _guard = EXECUTABLES.lock().unwrap();
        let sudo = self.0.join("sudo");
        fs::write(&sudo, script).unwrap();
        fs::set_permissions(&sudo, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn unprivileged(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    if unsafe { libc::geteuid() } == 0 {
        command.uid(65534).gid(65534);
    }
    command
}

fn process_output(command: &mut Command) -> Output {
    let _guard = EXECUTABLES.lock().unwrap();
    command.output().unwrap()
}

fn diagnostic(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn help_explains_privilege_requirement_without_opening_a_terminal() {
    let output = process_output(Command::new(BINARY).arg("--help"));
    assert!(output.status.success());
    let usage = String::from_utf8(output.stdout).unwrap();
    for text in [
        "--sudo",
        "--namespace NAME",
        "--demo",
        "--snapshot",
        "Root privileges are required",
    ] {
        assert!(usage.contains(text), "{text} missing from {usage}");
    }
    assert!(output.stderr.is_empty());
}

#[test]
fn version_reports_the_package_version_without_elevated_privileges() {
    let output = process_output(Command::new(BINARY).arg("--version"));
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        concat!("vis-virt-net ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unknown_cli_option_reports_an_error() {
    let output = process_output(Command::new(BINARY).arg("--missing-option"));
    assert!(!output.status.success());
    assert!(diagnostic(&output).contains("Unknown option --missing-option"));
    assert!(output.stdout.is_empty());
}

#[test]
fn namespace_option_requires_a_value() {
    let output = process_output(Command::new(BINARY).arg("--namespace"));
    assert!(!output.status.success());
    assert!(diagnostic(&output).contains("--namespace requires a name"));
}

#[test]
fn live_demo_and_snapshot_modes_reject_an_unprivileged_user() {
    let sandbox = Sandbox::new();
    let binary = sandbox.stage_binary();
    for args in [
        &[][..],
        &["--demo"],
        &["--snapshot"],
        &["--demo", "--snapshot"],
    ] {
        let output = process_output(unprivileged(&binary).args(args));
        assert!(!output.status.success(), "{args:?}");
        assert!(output.stdout.is_empty(), "{args:?}");
        assert!(
            diagnostic(&output).contains("requires root privileges"),
            "{args:?}"
        );
    }
}

#[test]
fn sudo_environment_variables_do_not_grant_permissions() {
    let sandbox = Sandbox::new();
    let binary = sandbox.stage_binary();
    let output = process_output(
        unprivileged(&binary)
            .env("SUDO_UID", "0")
            .env("SUDO_USER", "root")
            .arg("--snapshot"),
    );
    assert!(!output.status.success());
    assert!(diagnostic(&output).contains("requires root privileges"));
    assert!(output.stdout.is_empty());
}

#[test]
fn sudo_receives_the_absolute_binary_path_and_all_mode_arguments() {
    let sandbox = Sandbox::new();
    let binary = sandbox.stage_binary();
    sandbox.stage_sudo("#!/bin/sh\nprintf '%s\\n' \"$@\"\n");
    let output = process_output(unprivileged(&binary).env("PATH", &sandbox.0).args([
        "--sudo",
        "--demo",
        "--snapshot",
        "--namespace",
        "name with spaces",
    ]));
    assert!(output.status.success(), "{}", diagnostic(&output));
    let args = String::from_utf8(output.stdout).unwrap();
    let path = binary.canonicalize().unwrap();
    assert_eq!(
        args.lines().collect::<Vec<_>>(),
        [
            "-u",
            "root",
            "--",
            path.to_str().unwrap(),
            "--demo",
            "--snapshot",
            "--namespace",
            "name with spaces",
        ]
    );
}

#[test]
fn a_failed_sudo_exit_is_returned_to_the_caller() {
    let sandbox = Sandbox::new();
    let binary = sandbox.stage_binary();
    sandbox.stage_sudo("#!/bin/sh\nprintf 'authentication failed\\n' >&2\nexit 23\n");
    let output = process_output(unprivileged(&binary).env("PATH", &sandbox.0).arg("--sudo"));
    assert_eq!(output.status.code(), Some(23));
    assert!(diagnostic(&output).contains("authentication failed"));
}
