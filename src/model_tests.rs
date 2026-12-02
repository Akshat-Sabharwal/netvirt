use super::*;

fn namespace(name: &str, links: &[(&str, i64, i64, i64)]) -> Scope {
    Scope {
        name: name.into(),
        available: true,
        links: links
            .iter()
            .map(|(name, index, other_index, nsid)| Link {
                name: (*name).into(),
                kind: "veth".into(),
                index: *index,
                peer_index: Some(*other_index),
                peer_nsid: Some(*nsid),
                ..Link::default()
            })
            .collect(),
        ..Scope::default()
    }
}

#[test]
fn iproute_json_preserves_flags_aliases_master_and_ipv4_ipv6_addresses() {
    let links = parse_links(r#"[
        {"ifname":"v0","ifindex":8,"link_index":4,"link_netnsid":17,"flags":["UP","BROADCAST"],
         "operstate":"LOWERLAYERDOWN","ifalias":"Lab port","master":"br0",
         "linkinfo":{"info_kind":"veth"},"link_type":"ether","mtu":9000,
         "addr_info":[{"local":"192.0.2.2","prefixlen":24},{"local":"fd00::2","prefixlen":64},{"local":"ignored"}]},
        {"ifname":"lo","ifindex":1,"link_type":"loopback","flags":[]}
    ]"#).unwrap();
    let first = &links[0];
    assert_eq!(first.kind, "veth");
    assert!(first.admin_up);
    assert_eq!(first.operstate, "LOWERLAYERDOWN");
    assert_eq!(first.master.as_deref(), Some("br0"));
    assert_eq!(first.alias.as_deref(), Some("Lab port"));
    assert_eq!(first.addresses, ["192.0.2.2/24", "fd00::2/64"]);
    assert_eq!(first.peer_index, Some(4));
    assert_eq!(first.peer_nsid, Some(17));
    assert_eq!(first.raw["mtu"], 9000);
    assert_eq!(links[1].kind, "loopback");
    assert!(!links[1].admin_up);
    assert_eq!(links[1].operstate, "UNKNOWN");
    assert!(links[1].addresses.is_empty());
}

#[test]
fn named_gaps_and_repeated_ifindices_do_not_make_false_peer_edges() {
    let mut red = namespace("red", &[("r0", 4, 4, 1)]);
    red.ids.insert(1, "blue".into());
    let mut blue = namespace("blue", &[("b0", 4, 4, 1)]);
    let mut green = namespace("green", &[("g0", 4, 4, 1)]);
    green.ids.insert(1, "red".into());
    assert!(edges(&[red.clone(), blue.clone(), green.clone()]).is_empty());
    blue.ids.insert(1, "red".into());
    let matched = edges(&[red, blue, green]);
    assert_eq!(matched.len(), 1);
    assert_eq!((&matched[0].a_scope[..], &matched[0].a[..]), ("red", "r0"));
    assert_eq!((&matched[0].b_scope[..], &matched[0].b[..]), ("blue", "b0"));
}

#[test]
fn contradictory_cross_namespace_facts_are_not_treated_as_same_namespace_peers() {
    let mut scope = namespace("red", &[("v0", 1, 2, 18), ("v1", 2, 1, 18)]);
    scope.ids.insert(18, "blue".into());
    scope.links[0].peer_name = Some("v1".into());
    scope.links[1].peer_name = Some("v0".into());
    assert!(edges(&[scope]).is_empty());
}

#[test]
fn bridge_membership_is_local_and_never_inferred_from_other_master_kinds() {
    let mut scope = namespace("red", &[("port", 3, 4, 1), ("second", 5, 4, 1)]);
    scope.links[0].master = Some("bridge0".into());
    scope.links[1].master = Some("vrf0".into());
    scope.links.extend([
        Link {
            name: "bridge0".into(),
            kind: "bridge".into(),
            index: 6,
            ..Link::default()
        },
        Link {
            name: "vrf0".into(),
            kind: "vrf".into(),
            index: 7,
            ..Link::default()
        },
    ]);
    let actual = edges(&[scope]);
    assert_eq!(actual.len(), 2);
    let edge = &actual[0];
    assert_eq!(
        (&edge.kind[..], &edge.a[..], &edge.b[..]),
        ("bridge", "port", "bridge0")
    );
    assert_eq!(edge.a_scope, edge.b_scope);
    assert_eq!(
        (&actual[1].kind[..], &actual[1].a[..], &actual[1].b[..]),
        ("master", "second", "vrf0")
    );
}

#[test]
fn vlan_wires_follow_the_reported_parent_without_guessing_across_namespaces() {
    let mut scope = namespace("red", &[]);
    scope.links.extend([
        Link {
            name: "eth0".into(),
            index: 2,
            ..Link::default()
        },
        Link {
            name: "eth0.42".into(),
            kind: "vlan".into(),
            index: 3,
            peer_name: Some("eth0".into()),
            ..Link::default()
        },
    ]);
    assert_eq!(edges(&[scope.clone()])[0].kind, "vlan");
    scope.links[1].peer_nsid = Some(7);
    assert!(edges(&[scope.clone()]).is_empty());
    let mut remote = namespace("blue", &[]);
    remote.links.push(scope.links[0].clone());
    scope.ids.insert(7, "blue".into());
    let connections = edges(&[scope, remote]);
    assert_eq!(connections.len(), 1);
    assert_eq!(connections[0].b_scope, "blue");
    assert_eq!(connections[0].b, "eth0");
}
