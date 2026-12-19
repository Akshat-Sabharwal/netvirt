use crate::{
    model::{self, Scope, Snapshot},
    namespaces,
};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    io::{self, Read},
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const COMMAND_LIMIT: usize = 64 * 1024;
const INVENTORY_LIMIT: usize = 8 * 1024 * 1024;
const INVENTORY_TIMEOUT: Duration = Duration::from_secs(5);
static SHUTDOWN: AtomicBool = AtomicBool::new(false);

pub fn stop_worker_commands() {
    SHUTDOWN.store(true, Ordering::Relaxed);
}

#[derive(Default)]
struct Capture {
    bytes: Vec<u8>,
    truncated: bool,
}

impl Capture {
    fn drain(&mut self, pipe: &mut impl Read, limit: usize) -> io::Result<()> {
        let mut buffer = [0; 8192];
        // Yield to the other stream and the deadline even if this pipe stays ready.
        for _ in 0..32 {
            match pipe.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let saved = count.min(limit.saturating_sub(self.bytes.len()));
                    self.bytes.extend_from_slice(&buffer[..saved]);
                    self.truncated |= saved < count;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn display(&self) -> String {
        let mut output: String = String::from_utf8_lossy(&self.bytes)
            .chars()
            .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
            .collect();
        if self.truncated {
            output.push_str("\n[output truncated]\n");
        }
        output
    }
}

fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let descriptor = pipe.as_raw_fd();
    // The pipe owns this descriptor for the duration of both fcntl calls.
    unsafe {
        let flags = libc::fcntl(descriptor, libc::F_GETFL);
        if flags == -1 || libc::fcntl(descriptor, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn stop(child: &mut Child) {
    // process_group(0) creates a group with this child's PID.
    unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
    let _ = child.kill();
    let _ = child.wait();
}

fn capture(
    child: &mut Child,
    timeout: Duration,
    limit: usize,
) -> io::Result<(Option<ExitStatus>, Capture, Capture)> {
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;

    let (mut out, mut err) = (Capture::default(), Capture::default());
    let started = Instant::now();
    loop {
        out.drain(&mut stdout, limit)?;
        err.drain(&mut stderr, limit)?;
        let status = child.try_wait()?;
        if status.is_some() || SHUTDOWN.load(Ordering::Relaxed) || started.elapsed() >= timeout {
            // Catch the bytes written between the last read and process exit.
            out.drain(&mut stdout, limit)?;
            err.drain(&mut stderr, limit)?;
            return Ok((status, out, err));
        }
        thread::sleep(Duration::from_millis(5));
    }
}

fn execute(args: &[String], timeout: Duration, limit: usize) -> Result<(Capture, Capture), String> {
    if SHUTDOWN.load(Ordering::Relaxed) {
        return Err("Workspace closed".into());
    }
    let (program, arguments) = args.split_first().ok_or("Empty command")?;
    let mut child = Command::new(program)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
        .map_err(|error| format!("{program}: {error}"))?;

    match capture(&mut child, timeout, limit) {
        Ok((Some(status), output, error)) if status.success() => Ok((output, error)),
        Ok((Some(status), output, error)) => Err(format!(
            "{program}: {status}\n{}{}",
            error.display(),
            output.display()
        )),
        Ok((None, output, error)) => {
            stop(&mut child);
            Err(format!(
                "{program}: timed out after {:?}\n{}{}",
                timeout,
                error.display(),
                output.display()
            ))
        }
        Err(error) => {
            stop(&mut child);
            Err(format!("{program}: {error}"))
        }
    }
}

pub fn run(args: &[String], timeout: Duration) -> Result<String, String> {
    let (stdout, stderr) = execute(args, timeout, COMMAND_LIMIT)?;
    let mut result = stdout.display();
    let error = stderr.display();
    if !result.is_empty() && !result.ends_with('\n') && !error.is_empty() {
        result.push('\n');
    }
    result.push_str(&error);
    Ok(result)
}

pub fn create_host(args: &[String], timeout: Duration) -> Result<String, String> {
    let name = args.last().ok_or("Host name is required")?;
    namespaces::validate_folder(name)?;
    let mut output = run(args, timeout)?;
    let identity = namespaces::host_identity(name)
        .map_err(|error| format!("Could not identify host {name}: {error}"))?;
    let scope = Scope {
        name: name.clone(),
        ..Scope::default()
    };
    let setup = scoped(&scope, &["link", "set", "dev", "lo", "up"]);
    let result = run(&setup, timeout).and_then(|text| {
        namespaces::save_host(name, &identity)
            .map_err(|error| format!("Could not save host {name}: {error}"))?;
        Ok(text)
    });
    match result {
        Ok(text) => {
            output.push_str(&format!(
                "\n$ {}\n{text}\nCreated host {name}",
                shell_words::join(&setup)
            ));
            Ok(output)
        }
        Err(error) => {
            if namespaces::host_identity(name).is_ok_and(|current| current == identity) {
                let cleanup = vec!["ip".into(), "netns".into(), "delete".into(), name.clone()];
                if let Err(cleanup_error) = run(&cleanup, timeout) {
                    return Err(format!(
                        "{error}\nCould not remove incomplete host: {cleanup_error}"
                    ));
                }
            }
            Err(error)
        }
    }
}

pub fn scoped(scope: &Scope, args: &[&str]) -> Vec<String> {
    let mut command = vec!["ip".into()];
    if !scope.current {
        command.extend(["-n".into(), scope.name.clone()]);
    }
    command.extend(args.iter().map(|argument| argument.to_string()));
    command
}

fn json_array(args: Vec<String>) -> Result<Vec<Value>, String> {
    let (stdout, _) = execute(&args, INVENTORY_TIMEOUT, INVENTORY_LIMIT)?;
    if stdout.truncated {
        return Err(format!(
            "{}: JSON output exceeded the capture limit",
            args.join(" ")
        ));
    }
    serde_json::from_slice(&stdout.bytes)
        .map_err(|error| format!("{}: invalid JSON: {error}", args.join(" ")))
}

pub fn inventory() -> Snapshot {
    let mut result = Snapshot::default();
    let names = match json_array(vec![
        "ip".into(),
        "-j".into(),
        "netns".into(),
        "list".into(),
    ]) {
        Ok(items) => items
            .iter()
            .filter_map(|item| item["name"].as_str().map(str::to_owned))
            .collect::<BTreeSet<_>>(),
        Err(error) => {
            result.warnings.push(format!("Namespace registry: {error}"));
            BTreeSet::new()
        }
    };
    let mut current_name = "current".to_string();
    while names.contains(&current_name) {
        current_name.insert(0, '@');
    }
    let current = Scope {
        name: current_name,
        current: true,
        ..Scope::default()
    };
    result.scopes.push(current);
    result.scopes.extend(names.into_iter().map(|name| Scope {
        host: namespaces::is_host(&name),
        name,
        ..Scope::default()
    }));
    for scope in &mut result.scopes {
        inspect(scope);
    }
    result.edges = model::edges(&result.scopes);
    result
}

fn inspect(scope: &mut Scope) {
    let args = scoped(scope, &["-j", "-s", "-d", "address", "show"]);
    match execute(&args, INVENTORY_TIMEOUT, INVENTORY_LIMIT).and_then(|(stdout, _)| {
        if stdout.truncated {
            return Err("Link inventory exceeded the capture limit".into());
        }
        model::parse_links(&String::from_utf8_lossy(&stdout.bytes))
    }) {
        Ok(links) => {
            scope.available = true;
            scope.links = links;
        }
        Err(error) => {
            scope.error = Some(error);
            return;
        }
    }
    // A link dump can allocate peer IDs in this namespace, so query their names afterward.
    match json_array(scoped(scope, &["-j", "netns", "list-id"])) {
        Ok(ids) => {
            scope.ids = ids
                .iter()
                .filter_map(|item| Some((item["nsid"].as_i64()?, item["name"].as_str()?.into())))
                .collect();
        }
        Err(error) => scope.warnings.push(format!("Namespace IDs: {error}")),
    }
    for family in ["-4", "-6"] {
        for object in ["route", "rule"] {
            let mut args = vec!["-j", family, object, "show"];
            if object == "route" {
                args.extend(["table", "all"]);
            }
            match json_array(scoped(scope, &args)) {
                Ok(entries) => {
                    let target = if object == "route" {
                        &mut scope.routes
                    } else {
                        &mut scope.rules
                    };
                    target.extend(entries.into_iter().filter_map(|mut entry| {
                        entry
                            .as_object_mut()?
                            .insert("_family".into(), family.into());
                        Some(entry)
                    }));
                }
                Err(error) => scope.warnings.push(format!("{family} {object}: {error}")),
            }
        }
    }
}

// Only global options and ip's first object can select the invocation's namespace.
// Later words like "netns" may be part of a link operation or literal alias.
pub(super) fn ip_options(mut args: &[String]) -> (&[String], bool, bool) {
    let mut scoped = false;
    let mut dispatches = true;
    while let Some(argument) = args.first().map(String::as_str) {
        if argument == "--" {
            return (&args[1..], scoped, dispatches);
        }
        let Some(option) = argument.strip_prefix('-') else {
            break;
        };
        let option = option.strip_prefix('-').unwrap_or(option);
        if option.is_empty() {
            break;
        }
        let namespace = "netns".starts_with(option);
        let batch = "batch".starts_with(option);
        scoped |= namespace;
        dispatches &=
            !batch && !"Version".starts_with(option) && !matches!(option, "he" | "hel" | "help");
        let takes_value = namespace
            || batch
            || ["loops", "family"]
                .iter()
                .any(|name| name.starts_with(option))
            || (option.starts_with("rc") && "rcvbuf".starts_with(option));
        args = &args[(1 + usize::from(takes_value)).min(args.len())..];
    }
    (args, scoped, dispatches)
}

fn ip_has_scope(args: &[String]) -> bool {
    let (operands, scoped, _) = ip_options(args);
    if scoped {
        return true;
    }
    let mut arguments = operands.iter().map(String::as_str);
    // ip abbreviates objects and subcommands. Shorter "n"/"ne" select neighbor.
    let Some("netns" | "netn" | "net") = arguments.next() else {
        return false;
    };
    !arguments.next().is_some_and(|verb| {
        !verb.is_empty()
            && ("list-id".starts_with(verb) && verb.starts_with("list-") || "set".starts_with(verb))
    })
}

#[derive(Debug, PartialEq, Eq)]
pub enum NamespaceChange {
    Created(String),
    Deleted(String),
}

pub fn namespace_change(argv: &[String]) -> Option<NamespaceChange> {
    let (program, args) = argv.split_first()?;
    if program != "ip" {
        return None;
    }
    let ([object, operation, name], _, true) = ip_options(args) else {
        return None;
    };
    if !matches!(object.as_str(), "netns" | "netn" | "net") {
        return None;
    }
    match operation.as_str() {
        "a" | "ad" | "add" => Some(NamespaceChange::Created(name.clone())),
        "d" | "de" | "del" | "dele" | "delet" | "delete" => {
            Some(NamespaceChange::Deleted(name.clone()))
        }
        _ => None,
    }
}

pub fn command(scope: &Scope, input: &str) -> Result<Vec<String>, String> {
    let mut args = shell_words::split(input).map_err(|error| error.to_string())?;
    let Some(program) = args.first().map(String::as_str) else {
        return Err("Enter a command".into());
    };
    if !["ip", "bridge", "tc", "nft", "ping", "ping6", "sysctl"].contains(&program) {
        return Err("Allowed: ip, bridge, tc, nft, ping, ping6, sysctl".into());
    }
    if scope.current {
        return Ok(args);
    }
    if program == "ip" {
        if !ip_has_scope(&args[1..]) {
            args.splice(1..1, ["-n".into(), scope.name.clone()]);
        }
        return Ok(args);
    }
    let mut prefix = vec![
        "ip".into(),
        "netns".into(),
        "exec".into(),
        scope.name.clone(),
    ];
    prefix.append(&mut args);
    Ok(prefix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_namespace_changes_only_for_dispatched_namespace_operations() {
        let argv = |command| shell_words::split(command).unwrap();
        assert_eq!(
            namespace_change(&argv("ip -j netns add lab")),
            Some(NamespaceChange::Created("lab".into()))
        );
        assert_eq!(
            namespace_change(&argv("ip netn del lab")),
            Some(NamespaceChange::Deleted("lab".into()))
        );
        for command in [
            "ip -V netns add lab",
            "ip -batch plan.net netns add lab",
            "ip link set dev a netns lab",
            "ip netns list",
        ] {
            assert_eq!(namespace_change(&argv(command)), None);
        }
    }

    #[test]
    fn native_command_scopes_the_object_and_leaves_arguments_intact() {
        let scope = Scope {
            name: "blue".into(),
            ..Scope::default()
        };
        for (input, expected) in [
            (
                "ip link set dev v0 netns red",
                "ip -n blue link set dev v0 netns red",
            ),
            (
                "ip link set dev v0 alias '-n'",
                "ip -n blue link set dev v0 alias -n",
            ),
            (
                "ip -family inet -j netns list",
                "ip -family inet -j netns list",
            ),
            ("ip --netns red -j link show", "ip --netns red -j link show"),
            ("ip -j netns list-id", "ip -n blue -j netns list-id"),
            (
                "ping -c 2 192.0.2.1",
                "ip netns exec blue ping -c 2 192.0.2.1",
            ),
        ] {
            assert_eq!(command(&scope, input).unwrap().join(" "), expected);
        }
        assert!(command(&scope, "sh -c foo").is_err());
    }

    #[test]
    fn a_timed_out_command_does_not_wait_for_children_holding_its_pipes() {
        let started = Instant::now();
        let result = run(
            &["sh".into(), "-c".into(), "sleep 20 & wait".into()],
            Duration::from_millis(50),
        );
        assert!(result.unwrap_err().contains("timed out"));
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}

#[cfg(test)]
#[path = "system_tests.rs"]
mod coverage;
