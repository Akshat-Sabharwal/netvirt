use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Scope {
    pub name: String,
    pub current: bool,
    #[serde(default)]
    pub host: bool,
    pub available: bool,
    pub error: Option<String>,
    pub links: Vec<Link>,
    pub routes: Vec<Value>,
    pub rules: Vec<Value>,
    pub warnings: Vec<String>,
    #[serde(skip)]
    pub ids: HashMap<i64, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Link {
    pub index: i64,
    pub name: String,
    pub kind: String,
    pub admin_up: bool,
    pub operstate: String,
    pub alias: Option<String>,
    pub addresses: Vec<String>,
    pub master: Option<String>,
    pub peer_name: Option<String>,
    pub peer_index: Option<i64>,
    pub peer_nsid: Option<i64>,
    pub raw: Value,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub struct Edge {
    pub a_scope: String,
    pub a: String,
    pub b_scope: String,
    pub b: String,
    pub kind: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct Snapshot {
    pub scopes: Vec<Scope>,
    pub edges: Vec<Edge>,
    pub warnings: Vec<String>,
}

pub fn parse_links(raw: &str) -> Result<Vec<Link>, String> {
    let values: Vec<Value> =
        serde_json::from_str(raw).map_err(|e| format!("invalid link JSON: {e}"))?;
    Ok(values
        .into_iter()
        .map(|v| {
            let addresses = v["addr_info"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            Some(format!(
                                "{}/{}",
                                x["local"].as_str()?,
                                x["prefixlen"].as_u64()?
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Link {
                index: v["ifindex"].as_i64().unwrap_or(-1),
                name: v["ifname"].as_str().unwrap_or("?").to_string(),
                kind: v["linkinfo"]["info_kind"]
                    .as_str()
                    .or_else(|| v["link_type"].as_str())
                    .unwrap_or("device")
                    .to_string(),
                admin_up: v["flags"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|x| x == "UP")),
                operstate: v["operstate"].as_str().unwrap_or("UNKNOWN").into(),
                alias: v["ifalias"].as_str().map(str::to_string),
                addresses,
                master: v["master"].as_str().map(str::to_string),
                peer_name: v["link"].as_str().map(str::to_string),
                peer_index: v["link_index"].as_i64(),
                peer_nsid: v["link_netnsid"].as_i64(),
                raw: v,
            }
        })
        .collect())
}

pub fn edges(scopes: &[Scope]) -> Vec<Edge> {
    let mut out = Vec::new();
    for (si, s) in scopes.iter().enumerate() {
        for l in &s.links {
            if let Some(master) = l
                .master
                .as_ref()
                .and_then(|name| s.links.iter().find(|link| link.name == *name))
            {
                out.push(Edge {
                    a_scope: s.name.clone(),
                    a: l.name.clone(),
                    b_scope: s.name.clone(),
                    b: master.name.clone(),
                    kind: if master.kind == "bridge" {
                        "bridge"
                    } else {
                        "master"
                    }
                    .into(),
                });
            }
            if l.kind == "vlan" {
                let parent_scope = match l.peer_nsid {
                    None => Some(s),
                    Some(id) => s
                        .ids
                        .get(&id)
                        .and_then(|name| scopes.iter().find(|scope| scope.name == *name)),
                };
                if let Some((parent_scope, parent)) = parent_scope.and_then(|scope| {
                    let parent = scope.links.iter().find(|link| {
                        l.peer_name.as_ref().is_some_and(|name| link.name == *name)
                            || l.peer_index == Some(link.index)
                    })?;
                    (s.name != scope.name || l.name != parent.name).then_some((scope, parent))
                }) {
                    out.push(Edge {
                        a_scope: s.name.clone(),
                        a: l.name.clone(),
                        b_scope: parent_scope.name.clone(),
                        b: parent.name.clone(),
                        kind: "vlan".into(),
                    });
                }
            }
            if l.kind != "veth" {
                continue;
            }
            for (ti, t) in scopes.iter().enumerate() {
                for p in &t.links {
                    if p.kind != "veth"
                        || (si == ti && l.index == p.index)
                        || (si, l.index) >= (ti, p.index)
                    {
                        continue;
                    }
                    let matches = if si == ti {
                        l.peer_nsid.is_none()
                            && p.peer_nsid.is_none()
                            && l.peer_name.as_deref() == Some(&p.name)
                            && p.peer_name.as_deref() == Some(&l.name)
                    } else {
                        let forward = l.peer_index == Some(p.index)
                            && l.peer_nsid
                                .and_then(|id| s.ids.get(&id))
                                .is_some_and(|n| n == &t.name);
                        let reverse = p.peer_index == Some(l.index)
                            && p.peer_nsid
                                .and_then(|id| t.ids.get(&id))
                                .is_some_and(|n| n == &s.name);
                        let reverse_consistent = p.peer_index == Some(l.index)
                            && p.peer_nsid
                                .and_then(|id| t.ids.get(&id))
                                .is_none_or(|n| n == &s.name);
                        let forward_consistent = l.peer_index == Some(p.index)
                            && l.peer_nsid
                                .and_then(|id| s.ids.get(&id))
                                .is_none_or(|n| n == &t.name);
                        l.peer_name.is_none()
                            && p.peer_name.is_none()
                            && l.peer_nsid.is_some()
                            && p.peer_nsid.is_some()
                            && if s.current || t.current {
                                (forward && reverse_consistent) || (reverse && forward_consistent)
                            } else {
                                forward && reverse
                            }
                    };
                    if matches {
                        out.push(Edge {
                            a_scope: s.name.clone(),
                            a: l.name.clone(),
                            b_scope: t.name.clone(),
                            b: p.name.clone(),
                            kind: "veth".into(),
                        });
                    }
                }
            }
        }
    }
    out
}

pub fn demo() -> Snapshot {
    let mut current = Scope {
        name: "current".into(),
        current: true,
        available: true,
        links: parse_links(
            r#"[
            {"ifindex":1, "ifname":"lo", "flags":["UP"], "operstate":"UNKNOWN",
             "link_type":"loopback", "addr_info":[{"local":"127.0.0.1", "prefixlen":8}]},
            {"ifindex":7, "ifname":"veth-host", "flags":["UP"], "operstate":"UP",
             "link_index":4, "link_netnsid":0, "linkinfo":{"info_kind":"veth"},
             "addr_info":[{"family":"inet", "local":"10.42.0.1", "prefixlen":24},
                          {"family":"inet6", "local":"fd42::1", "prefixlen":64}]},
            {"ifindex":8, "ifname":"br-lab", "flags":["UP"], "operstate":"UP",
             "ifalias":"Lab bridge", "linkinfo":{"info_kind":"bridge"},
             "addr_info":[{"local":"10.43.0.1", "prefixlen":24}]},
            {"ifindex":9, "ifname":"veth-lab", "flags":["UP"], "operstate":"UP",
             "master":"br-lab", "link_index":5, "link_netnsid":1, "linkinfo":{"info_kind":"veth"}},
            {"ifindex":10, "ifname":"veth-unknown", "flags":[], "operstate":"DOWN",
             "link_index":55, "link_netnsid":9, "linkinfo":{"info_kind":"veth"}}
        ]"#,
        )
        .expect("valid demo links"),
        routes: vec![
            json!({"_family":"-4","dst":"10.42.0.0/24","dev":"veth-host","prefsrc":"10.42.0.1","protocol":"kernel"}),
            json!({"_family":"-4","dst":"10.43.0.0/24","dev":"br-lab","prefsrc":"10.43.0.1","protocol":"kernel"}),
            json!({"_family":"-6","dst":"fd42::/64","dev":"veth-host","metric":256}),
        ],
        rules: vec![json!({"_family":"-4","priority":32766,"src":"all","table":"main"})],
        ..Scope::default()
    };
    current
        .ids
        .extend([(0, "blue".into()), (1, "orange".into())]);
    let blue = Scope {
        name: "blue".into(),
        available: true,
        links: parse_links(
            r#"[
            {"ifindex":4, "ifname":"eth-blue", "flags":["UP"], "operstate":"UP",
             "link_index":7, "link_netnsid":2, "linkinfo":{"info_kind":"veth"},
             "addr_info":[{"family":"inet", "local":"10.42.0.2", "prefixlen":24},
                          {"family":"inet6", "local":"fd42::2", "prefixlen":64}]}
        ]"#,
        )
        .expect("valid demo links"),
        routes: vec![
            json!({"_family":"-4","dst":"default","gateway":"10.42.0.1","dev":"eth-blue"}),
            json!({"_family":"-6","dst":"fd43::/64","gateway":"fd42::1","dev":"eth-blue","table":"170","metric":32}),
        ],
        rules: vec![
            json!({"_family":"-4","priority":32766,"src":"all","table":"main"}),
            json!({"_family":"-6","priority":12000,"src":"all","dst":"fd43::","dstlen":64,"table":"170"}),
        ],
        ..Scope::default()
    };
    let orange = Scope {
        name: "orange".into(),
        host: true,
        available: true,
        links: parse_links(
            r#"[
            {"ifindex":5, "ifname":"eth-orange", "flags":["UP"], "operstate":"UP",
             "link_index":9, "link_netnsid":3, "linkinfo":{"info_kind":"veth"},
             "addr_info":[{"local":"10.43.0.2", "prefixlen":24}]}
        ]"#,
        )
        .expect("valid demo links"),
        ..Scope::default()
    };
    let scopes = vec![current, blue, orange];
    Snapshot {
        edges: edges(&scopes),
        scopes,
        warnings: vec!["Demo data · network commands disabled".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_json_is_an_error() {
        assert!(parse_links("not json").is_err());
    }
    #[test]
    fn same_scope_needs_reciprocal_names() {
        let s = Scope { links: parse_links(r#"[{"ifindex":1,"ifname":"a","link":"b","linkinfo":{"info_kind":"veth"}},{"ifindex":2,"ifname":"b","link":"a","linkinfo":{"info_kind":"veth"}}]"#).unwrap(), ..Default::default() };
        assert_eq!(edges(&[s]).len(), 1);
    }
    #[test]
    fn unknown_indexes_do_not_make_edges() {
        let mut a = Scope {
            name: "a".into(),
            current: true,
            ..Default::default()
        };
        let mut b = Scope {
            name: "b".into(),
            ..Default::default()
        };
        a.links=parse_links(r#"[{"ifindex":1,"ifname":"a","link_index":1,"link_netnsid":3,"linkinfo":{"info_kind":"veth"}}]"#).unwrap();
        b.links=parse_links(r#"[{"ifindex":1,"ifname":"b","link_index":1,"link_netnsid":4,"linkinfo":{"info_kind":"veth"}}]"#).unwrap();
        assert!(edges(&[a.clone(), b.clone()]).is_empty());
        a.ids.insert(3, "b".into());
        assert_eq!(edges(&[a.clone(), b.clone()]).len(), 1);
        b.ids.insert(4, "other".into());
        assert!(edges(&[a, b]).is_empty());
    }
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod coverage;
