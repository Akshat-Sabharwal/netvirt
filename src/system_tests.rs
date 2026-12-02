use super::*;

fn input(script: &str) -> Vec<String> {
    vec!["/bin/sh".into(), "-c".into(), script.into()]
}

#[test]
fn runner_captures_stdout_and_stderr_as_separate_lines() {
    let output = run(
        &input("printf data; printf diagnostic >&2"),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(output, "data\ndiagnostic");
}

#[test]
fn unsuccessful_command_reports_status_and_both_streams() {
    let error = run(
        &input("printf output; printf problem >&2; exit 7"),
        Duration::from_secs(2),
    )
    .unwrap_err();
    for text in ["exit status: 7", "problem", "output"] {
        assert!(error.contains(text), "missing {text:?}: {error}");
    }
}

#[test]
fn runner_has_closed_stdin_and_removes_terminal_controls() {
    let output = run(
        &input(r#"if read -r value; then exit 9; fi; printf 'a\033[31m\tvalue\000\n'"#),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(output, "a[31m\tvalue\n");
}

#[test]
fn capture_marks_only_output_that_exceeds_the_limit() {
    let mut capture = Capture::default();
    capture.drain(&mut &b"12345"[..], 5).unwrap();
    assert_eq!(capture.display(), "12345");
    capture.drain(&mut &b"extra"[..], 5).unwrap();
    assert!(capture.truncated);
    assert_eq!(capture.display(), "12345\n[output truncated]\n");
}

#[test]
fn a_child_writing_both_pipes_cannot_deadlock_and_both_outputs_are_bounded() {
    let (out, err) = execute(
        &input(
            r#"
        i=0
        while [ "$i" -lt 8192 ]; do
            printf 'abcdefghijklmnop'
            printf 'qrstuvwxyz012345' >&2
            i=$((i+1))
        done
    "#,
        ),
        Duration::from_secs(3),
        4096,
    )
    .unwrap();
    assert_eq!(out.bytes.len(), 4096);
    assert_eq!(err.bytes.len(), 4096);
    assert!(out.truncated && err.truncated);
}

#[test]
fn json_read_uses_stdout_only_and_requires_an_array() {
    let array = json_array(input(r#"printf '[{"name":"blue"}]'; printf warning >&2"#)).unwrap();
    assert_eq!(array[0]["name"], "blue");
    assert!(json_array(input(r#"printf '{"name":"blue"}'"#))
        .unwrap_err()
        .contains("invalid JSON"));
    assert!(json_array(input("printf '[broken'"))
        .unwrap_err()
        .contains("invalid JSON"));
}

#[test]
fn runner_reports_empty_commands_and_missing_executables() {
    let timeout = Duration::from_secs(2);
    assert_eq!(run(&[], timeout).unwrap_err(), "Empty command");
    let error = run(
        &["/vis-virt-net-test-nonexistent-executable".into()],
        timeout,
    )
    .unwrap_err();
    assert!(error.contains("vis-virt-net-test-nonexistent-executable"));
    assert!(error.contains("No such file"));
}

#[test]
fn command_bar_rejects_shell_programs_and_bad_quoting() {
    let scope = Scope::default();
    for text in [
        "",
        "   ",
        "sh -c 'ip link show'",
        "sudo ip link",
        "ip link set alias 'unfinished",
    ] {
        assert!(command(&scope, text).is_err(), "accepted {text:?}");
    }
}

#[test]
fn scoped_native_tools_stay_in_their_intended_namespace() {
    let scope = Scope {
        name: "with spaces".into(),
        ..Scope::default()
    };
    for (input, expected) in [
        (
            "bridge link show",
            "ip netns exec 'with spaces' bridge link show",
        ),
        ("tc qdisc show", "ip netns exec 'with spaces' tc qdisc show"),
        (
            "nft list ruleset",
            "ip netns exec 'with spaces' nft list ruleset",
        ),
        (
            "sysctl net.ipv4.ip_forward",
            "ip netns exec 'with spaces' sysctl net.ipv4.ip_forward",
        ),
        (
            "ip --family inet6 route show",
            "ip -n 'with spaces' --family inet6 route show",
        ),
        ("ip -all netns list", "ip -all netns list"),
        ("ip -n blue netns list-id", "ip -n blue netns list-id"),
        (
            "ip netns set blue 3",
            "ip -n 'with spaces' netns set blue 3",
        ),
        ("ip -- link show", "ip -n 'with spaces' -- link show"),
    ] {
        assert_eq!(
            command(&scope, input).unwrap(),
            shell_words::split(expected).unwrap(),
            "{input}"
        );
    }
}

#[test]
fn namespace_change_only_counts_named_additions_and_deletions() {
    let change = |text| namespace_change(&shell_words::split(text).unwrap());
    assert_eq!(
        change("ip -n blue netn ad 'other room'"),
        Some(NamespaceChange::Created("other room".into()))
    );
    assert_eq!(
        change("ip -- netns delete 'other room'"),
        Some(NamespaceChange::Deleted("other room".into()))
    );
    for line in [
        "bridge netns add blue",
        "ip netns exec blue ip netns add green",
        "ip netns attach blue 1",
        "ip -all netns delete",
        "ip -help netns add blue",
    ] {
        assert_eq!(change(line), None, "{line}");
    }
}
