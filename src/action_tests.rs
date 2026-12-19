use super::*;
use crate::model::{self, Snapshot};
use serde_json::json;

fn check(snapshot: &Snapshot, index: usize, action: Action, fields: &[&str], expected: &str) {
    let scope = &snapshot.scopes[index];
    let mut form = Form::new(action, scope, "eth-blue");
    assert_eq!(form.fields.len(), fields.len(), "{action:?}");
    form.values = fields.iter().map(|field| (*field).into()).collect();
    let argv = form
        .build(scope, &snapshot.scopes)
        .unwrap_or_else(|error| panic!("{action:?}: {error}"));
    assert_eq!(argv, shell_words::split(expected).unwrap(), "{action:?}");
    assert_eq!(
        form.preview(scope, &snapshot.scopes),
        (shell_words::join(argv), None),
        "{action:?}"
    );
}

#[test]
fn namespace_actions_target_the_registry_and_veth_uses_both_endpoint_scopes() {
    let demo = model::demo();
    check(
        &demo,
        1,
        CreateNamespace,
        &["violet"],
        "ip netns add violet",
    );
    check(&demo, 0, DeleteNamespace, &["blue"], "ip netns delete blue");
    check(
        &demo,
        1,
        CreateVeth,
        &["a0", "blue", "b0", "orange"],
        "ip link add name a0 netns blue type veth peer name b0 netns orange",
    );
    check(
        &demo,
        1,
        CreateVeth,
        &["a0", "current", "b0", "blue"],
        "ip link add name a0 type veth peer name b0 netns blue",
    );
    check(
        &demo,
        0,
        CreateVeth,
        &["a0", "current", "b0", "current"],
        "ip link add name a0 type veth peer name b0",
    );
}

#[test]
fn creates_virtual_links_in_the_selected_namespace() {
    let demo = model::demo();
    check(
        &demo,
        1,
        CreateBridge,
        &["br0"],
        "ip -n blue link add name br0 type bridge",
    );
    check(
        &demo,
        1,
        CreateDummy,
        &["dm0"],
        "ip -n blue link add name dm0 type dummy",
    );
    check(
        &demo,
        1,
        CreateVlan,
        &["vlan", "eth-blue", "04094"],
        "ip -n blue link add link eth-blue name vlan type vlan id 4094",
    );
}

#[test]
fn sets_interface_state_alias_mtu_and_name_as_exact_argv() {
    let demo = model::demo();
    check(
        &demo,
        1,
        LinkState,
        &["eth-blue", "up"],
        "ip -n blue link set dev eth-blue up",
    );
    check(
        &demo,
        1,
        LinkState,
        &["eth-blue", "down"],
        "ip -n blue link set dev eth-blue down",
    );
    check(
        &demo,
        1,
        LinkAlias,
        &["eth-blue", "left side"],
        "ip -n blue link set dev eth-blue alias 'left side'",
    );
    check(
        &demo,
        1,
        LinkAlias,
        &["eth-blue", ""],
        "ip -n blue link set dev eth-blue alias ''",
    );
    check(
        &demo,
        1,
        LinkMtu,
        &["eth-blue", "1450"],
        "ip -n blue link set dev eth-blue mtu 1450",
    );
    check(
        &demo,
        1,
        RenameLink,
        &["eth-blue", "uplink"],
        "ip -n blue link set dev eth-blue name uplink",
    );
    check(
        &demo,
        1,
        DeleteLink,
        &["eth-blue"],
        "ip -n blue link delete dev eth-blue",
    );
}

#[test]
fn bridge_operations_use_link_master_and_bridge_options() {
    let demo = model::demo();
    check(
        &demo,
        0,
        AttachBridge,
        &["veth-lab", "br-lab"],
        "ip link set dev veth-lab master br-lab",
    );
    check(
        &demo,
        0,
        DetachBridge,
        &["veth-lab"],
        "ip link set dev veth-lab nomaster",
    );
    for state in ["0", "1"] {
        check(
            &demo,
            0,
            BridgeStp,
            &["br-lab", state],
            &format!("ip link set dev br-lab type bridge stp_state {state}"),
        );
    }
}

#[test]
fn moves_interfaces_to_named_and_process_namespaces() {
    let demo = model::demo();
    check(
        &demo,
        1,
        MoveLink,
        &["eth-blue", "orange"],
        "ip -n blue link set dev eth-blue netns orange",
    );
    check(
        &demo,
        1,
        MoveLink,
        &["eth-blue", "current"],
        &format!(
            "ip -n blue link set dev eth-blue netns /proc/{}/ns/net",
            std::process::id()
        ),
    );
}

#[test]
fn address_and_route_operations_preserve_prefixes_tables_and_optional_flags() {
    let demo = model::demo();
    check(
        &demo,
        1,
        AddAddress,
        &["fd12::1/64", "eth-blue"],
        "ip -n blue address add fd12::1/64 dev eth-blue",
    );
    check(
        &demo,
        1,
        DeleteAddress,
        &["192.0.2.2/24", "eth-blue"],
        "ip -n blue address delete 192.0.2.2/24 dev eth-blue",
    );
    check(
        &demo,
        1,
        AddRoute,
        &["6", "default", "fd12::1", "", "", ""],
        "ip -n blue -6 route add default via fd12::1",
    );
    check(
        &demo,
        1,
        ReplaceRoute,
        &["6", "fd12::/64", "", "eth-blue", "100", "0"],
        "ip -n blue -6 route replace fd12::/64 dev eth-blue table 100 metric 0",
    );
    check(
        &demo,
        1,
        DeleteRoute,
        &["4", "default", "", "", "100", "25"],
        "ip -n blue -4 route delete default table 100 metric 25",
    );
}

#[test]
fn rules_forwarding_and_route_lookup_use_the_chosen_ip_family() {
    let demo = model::demo();
    check(
        &demo,
        1,
        AddRule,
        &["4", "150", "192.0.2.0/24", "all", "200"],
        "ip -n blue -4 rule add priority 150 from 192.0.2.0/24 to all table 200",
    );
    check(
        &demo,
        1,
        DeleteRule,
        &["6", "12000", "all", "fd43::/64", "170"],
        "ip -n blue -6 rule delete priority 12000 from all to fd43::/64 table 170",
    );
    check(
        &demo,
        1,
        Forwarding,
        &["6", "0"],
        "ip netns exec blue sysctl -w net.ipv6.conf.all.forwarding=0",
    );
    check(
        &demo,
        0,
        Forwarding,
        &["4", "1"],
        "sysctl -w net.ipv4.ip_forward=1",
    );
    check(
        &demo,
        1,
        RouteLookup,
        &["4", "198.51.100.8", "192.0.2.1", "eth-blue"],
        "ip -n blue -4 route get 198.51.100.8 from 192.0.2.1 iif eth-blue",
    );
}

#[test]
fn diagnostics_are_scoped_and_probe_target_cannot_be_parsed_as_ping_flag() {
    let demo = model::demo();
    check(
        &demo,
        1,
        Ping,
        &["-fake-flag", "10"],
        "ip netns exec blue ping -n -c 10 -W 2 -- -fake-flag",
    );
    check(&demo, 1, Neighbors, &["6", ""], "ip -n blue -6 neigh show");
    check(
        &demo,
        1,
        Neighbors,
        &["4", "eth-blue"],
        "ip -n blue -4 neigh show dev eth-blue",
    );
    check(
        &demo,
        1,
        LinkStats,
        &["eth-blue"],
        "ip -n blue -s link show dev eth-blue",
    );
    check(
        &demo,
        1,
        Firewall,
        &[],
        "ip netns exec blue nft list ruleset",
    );
    check(&demo, 0, Firewall, &[], "nft list ruleset");
}

#[test]
fn invalid_numeric_fields_and_choices_never_produce_executable_commands() {
    let demo = model::demo();
    let scope = &demo.scopes[1];
    for (action, index, invalid) in [
        (CreateVlan, 2, "0"),
        (CreateVlan, 2, "4095"),
        (LinkMtu, 1, "-1"),
        (LinkMtu, 1, "4294967296"),
        (LinkState, 1, "on"),
        (RouteLookup, 0, "3"),
        (Forwarding, 1, "yes"),
    ] {
        let mut form = Form::new(action, scope, "eth-blue");
        form.values[index] = invalid.into();
        assert!(
            form.build(scope, &demo.scopes).is_err(),
            "{action:?} accepted {invalid}"
        );
    }
    let mut ping = Form::new(Ping, scope, "");
    ping.values[0] = "192.0.2.8".into();
    for invalid in ["0", "11", "many"] {
        ping.values[1] = invalid.into();
        let (preview, error) = ping.preview(scope, &demo.scopes);
        assert!(preview.contains(&format!("-c {invalid}")));
        assert!(error.is_some());
        assert!(ping.build(scope, &demo.scopes).is_err());
    }
}

#[test]
fn disappeared_targets_are_rejected_and_process_namespace_is_not_a_deletion_choice() {
    let demo = model::demo();
    let scope = &demo.scopes[1];
    let mut form = Form::new(MoveLink, scope, "eth-blue");
    assert!(form
        .build(scope, &demo.scopes)
        .unwrap_err()
        .contains("different"));
    form.values[1] = "missing".into();
    assert!(form
        .build(scope, &demo.scopes)
        .unwrap_err()
        .contains("existing"));
    let mut veth = Form::new(CreateVeth, scope, "");
    veth.values[3] = "missing".into();
    let (preview, error) = veth.preview(scope, &demo.scopes);
    assert!(preview.ends_with("netns missing"));
    assert_eq!(error.as_deref(), Some("Unknown namespace: missing"));
    let delete = Form::new(DeleteNamespace, &demo.scopes[0], "");
    assert!(delete.values[0].is_empty());
    assert_eq!(
        delete.choices(&demo.scopes[0], &demo.scopes),
        [
            ("blue".into(), "blue".into()),
            ("orange".into(), "orange (host)".into()),
        ]
    );
}

#[test]
fn rule_deletion_matches_family_and_accepts_numeric_kernel_table_values() {
    let mut demo = model::demo();
    demo.scopes[1].rules.extend([
        json!({"_family":"-4","priority":901,"src":"all","table":44}),
        json!({"_family":"-6","priority":901,"src":"all","table":44}),
    ]);
    check(
        &demo,
        1,
        DeleteRule,
        &["4", "901", "all", "all", "44"],
        "ip -n blue -4 rule delete priority 901 from all to all table 44",
    );
    let scope = &demo.scopes[1];
    let mut form = Form::new(DeleteRule, scope, "");
    form.values[1] = "901".into();
    form.values[4] = "45".into();
    assert!(form.build(scope, &demo.scopes).is_err());
}

#[test]
fn text_payload_is_preserved_as_one_argument_and_nul_is_rejected() {
    let demo = model::demo();
    let scope = &demo.scopes[1];
    let mut alias = Form::new(LinkAlias, scope, "eth-blue");
    alias.values[1] = "two words; example".into();
    let args = alias.build(scope, &demo.scopes).unwrap();
    assert_eq!(args.last().unwrap(), "two words; example");
    alias.values[1] = "a\0b".into();
    assert_eq!(
        alias.build(scope, &demo.scopes).unwrap_err(),
        "NUL is not allowed"
    );
}

#[test]
fn scoped_link_choices_bind_commands_to_the_endpoint_namespace() {
    let mut a = model::Scope {
        name: "lab.a".into(),
        ..Default::default()
    };
    let mut b = model::Scope {
        name: "lab.b".into(),
        ..Default::default()
    };
    a.links.push(model::Link {
        name: "veth0".into(),
        kind: "veth".into(),
        ..Default::default()
    });
    b.links.push(model::Link {
        name: "veth0".into(),
        kind: "veth".into(),
        ..Default::default()
    });
    b.links.push(model::Link {
        name: "br0".into(),
        kind: "bridge".into(),
        ..Default::default()
    });
    let scopes = vec![a, b];
    let mut form = Form::new(AddAddress, &scopes[0], "");
    form.all_links = true;
    form.field = 1;
    assert_eq!(form.choices(&scopes[0], &scopes).len(), 3);
    form.values = vec!["10.0.0.1/24".into(), "lab.b::veth0".into()];
    let args = form.build(&scopes[0], &scopes).unwrap();
    assert_eq!(
        args,
        [
            "ip",
            "-n",
            "lab.b",
            "address",
            "add",
            "10.0.0.1/24",
            "dev",
            "veth0"
        ]
    );
    assert_eq!(form.preview(&scopes[0], &scopes).0, shell_words::join(args));
    assert!(form.build(&scopes[0], &scopes[..1]).is_err());
    let mut attach = Form::new(AttachBridge, &scopes[0], "");
    attach.all_links = true;
    attach.values = vec!["lab.a::veth0".into(), "lab.b::br0".into()];
    assert!(attach.build(&scopes[0], &scopes).is_err());
}
