use crate::{model::Scope, system};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    CreateNamespace,
    CreateHost,
    CreateGroup,
    DeleteNamespace,
    DeleteHost,
    DeleteGroup,
    CreateVeth,
    CreateBridge,
    CreateDummy,
    CreateVlan,
    LinkState,
    LinkAlias,
    LinkMtu,
    RenameLink,
    MoveLink,
    DeleteLink,
    AttachBridge,
    DetachBridge,
    BridgeStp,
    AddAddress,
    DeleteAddress,
    AddRoute,
    ReplaceRoute,
    DeleteRoute,
    AddRule,
    DeleteRule,
    Forwarding,
    Ping,
    RouteLookup,
    Neighbors,
    LinkStats,
    Firewall,
}
use Action::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Create,
    Add,
    Set,
    Connect,
    Remove,
    Inspect,
}

impl Verb {
    pub const ALL: [Self; 6] = [
        Self::Create,
        Self::Add,
        Self::Set,
        Self::Connect,
        Self::Remove,
        Self::Inspect,
    ];

    pub fn label(self) -> &'static str {
        self.tile().1
    }

    pub fn tile(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Create => ("⊕", "Create", "Build resources"),
            Self::Add => ("+", "Add", "Add IPs and routes"),
            Self::Set => ("≡", "Set", "Change settings"),
            Self::Connect => ("⇄", "Connect", "Wire or move links"),
            Self::Remove => ("−", "Remove", "Delete resources"),
            Self::Inspect => ("◎", "Inspect", "Probe and diagnose"),
        }
    }

    pub fn shortcut(self) -> char {
        match self {
            Self::Create => 'c',
            Self::Add => 'a',
            Self::Set => 's',
            Self::Connect => 'w',
            Self::Remove => 'd',
            Self::Inspect => 'i',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Namespace,
    Host,
    Interface,
    Bridge,
    Address,
    Route,
    Policy,
    Firewall,
}

impl Resource {
    pub fn tile(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Namespace => ("◆", "Namespace", "Isolated network stack"),
            Self::Host => ("▤", "Host", "Virtual network endpoint"),
            Self::Interface => ("●", "Interface", "Local Ethernet and virtual links"),
            Self::Bridge => ("▣", "Bridge", "Layer 2 switch and its ports"),
            Self::Address => ("◦", "IP address", "IPv4 or IPv6 addressing"),
            Self::Route => ("↗", "Route", "Destination and next hop"),
            Self::Policy => ("≡", "Routing policy", "Rules and packet forwarding"),
            Self::Firewall => ("◇", "Firewall", "Namespace packet filter"),
        }
    }
}

pub struct Operation {
    pub action: Action,
    pub verb: Verb,
    pub resource: Resource,
    pub title: &'static str,
    pub help: &'static str,
}

macro_rules! operation {
    ($action:ident, $verb:ident, $resource:ident, $title:literal, $help:literal) => {
        Operation {
            action: $action,
            verb: Verb::$verb,
            resource: Resource::$resource,
            title: $title,
            help: $help,
        }
    };
}

pub const OPERATIONS: &[Operation] = &[
    operation!(
        CreateNamespace,
        Create,
        Namespace,
        "Create namespace",
        "Create a named network stack and switch to it when ready."
    ),
    operation!(CreateGroup, Create, Namespace, "Create namespace group", "Create a directory-like group for dotted namespace names."),
    operation!(
        CreateVeth,
        Create,
        Interface,
        "Create veth pair",
        "Connect two virtual Ethernet endpoints in the same or different namespaces."
    ),
    operation!(
        CreateDummy,
        Create,
        Interface,
        "Create dummy interface",
        "Create a software-only interface for local addresses or routing tests."
    ),
    operation!(
        CreateVlan,
        Create,
        Interface,
        "Create VLAN interface",
        "Add an 802.1Q interface on a parent link for one VLAN ID."
    ),
    operation!(
        CreateBridge,
        Create,
        Bridge,
        "Create bridge",
        "Create a software Ethernet switch. Attach interfaces to add ports."
    ),
    operation!(CreateHost, Create, Host, "Create host", "Create a virtual host with an isolated network stack and enabled loopback. Connect its ports using veth pairs."),
    operation!(
        AddAddress,
        Add,
        Address,
        "Add address",
        "Assign a CIDR address to an interface."
    ),
    operation!(
        AddRoute,
        Add,
        Route,
        "Add route",
        "Add a destination to a routing table."
    ),
    operation!(
        AddRule,
        Add,
        Policy,
        "Add policy rule",
        "Look up a routing table when a packet matches the selectors."
    ),
    operation!(
        LinkState,
        Set,
        Interface,
        "Set link state",
        "Set the administrative state of a link to UP or DOWN."
    ),
    operation!(
        LinkAlias,
        Set,
        Interface,
        "Set link alias",
        "Set or clear the kernel's descriptive interface alias."
    ),
    operation!(
        LinkMtu,
        Set,
        Interface,
        "Set link MTU",
        "Change the interface's maximum transmission unit in bytes."
    ),
    operation!(
        RenameLink,
        Set,
        Interface,
        "Rename link",
        "Give an interface a new name. Linux may require it to be down."
    ),
    operation!(
        BridgeStp,
        Set,
        Bridge,
        "Set bridge spanning tree",
        "Enable or disable the bridge's Spanning Tree Protocol."
    ),
    operation!(
        ReplaceRoute,
        Set,
        Route,
        "Replace route",
        "Install a route or replace the matching route in its table."
    ),
    operation!(
        Forwarding,
        Set,
        Policy,
        "Set IP forwarding",
        "Control whether this namespace forwards packets between interfaces."
    ),
    operation!(
        AttachBridge,
        Connect,
        Bridge,
        "Attach link to bridge",
        "Make an interface a port of an existing bridge."
    ),
    operation!(
        DetachBridge,
        Connect,
        Bridge,
        "Detach link from bridge",
        "Remove an interface from its current master."
    ),
    operation!(
        MoveLink,
        Connect,
        Interface,
        "Move link to namespace",
        "Move a supported interface into a different network namespace."
    ),
    operation!(
        DeleteNamespace,
        Remove,
        Namespace,
        "Delete namespace",
        "Remove the named handle. If it is active, switch to the current namespace. Running processes can keep the removed namespace alive."
    ),
    operation!(DeleteGroup, Remove, Namespace, "Remove namespace group", "Remove the saved group. Child namespaces keep their full names."),
    operation!(
        DeleteLink,
        Remove,
        Interface,
        "Delete link",
        "Remove a virtual interface. Deleting either end of a veth removes both ends."
    ),
    operation!(
        DeleteAddress,
        Remove,
        Address,
        "Delete address",
        "Remove a CIDR address from its interface."
    ),
    operation!(
        DeleteRoute,
        Remove,
        Route,
        "Delete route",
        "Remove the matching destination from a routing table."
    ),
    operation!(
        DeleteRule,
        Remove,
        Policy,
        "Delete policy rule",
        "Remove the rule that exactly matches the entered priority, selectors, and table."
    ),
    operation!(DeleteHost, Remove, Host, "Delete host", "Remove the virtual host and its named network namespace."),
    operation!(
        Ping,
        Inspect,
        Address,
        "Ping",
        "Send a bounded ICMP probe from the selected namespace."
    ),
    operation!(
        RouteLookup,
        Inspect,
        Route,
        "Route lookup",
        "Ask Linux which route it would use for a destination and source."
    ),
    operation!(
        Neighbors,
        Inspect,
        Address,
        "Show neighbor cache",
        "Show IPv4 ARP or IPv6 neighbor discovery entries."
    ),
    operation!(
        LinkStats,
        Inspect,
        Interface,
        "Show link counters",
        "Show packet, byte, error, and drop counters for an interface."
    ),
    operation!(
        Firewall,
        Inspect,
        Firewall,
        "Show firewall ruleset",
        "List nftables tables, chains, and rules in the selected namespace."
    ),
];

impl Action {
    pub fn operation(self) -> &'static Operation {
        OPERATIONS
            .iter()
            .find(|entry| entry.action == self)
            .expect("listed action")
    }
}

#[derive(Clone, Copy)]
pub enum Input {
    Text,
    Namespace,
    NamedNamespace,
    Host,
    Interface,
    Bridge,
    Choice(&'static [(&'static str, &'static str)]),
}

impl Input {
    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::Text
                | Self::Interface
                | Self::Bridge
                | Self::Namespace
                | Self::NamedNamespace
                | Self::Host
        )
    }
}

pub struct Field {
    pub label: &'static str,
    pub help: &'static str,
    pub input: Input,
}

const fn field(label: &'static str, help: &'static str, input: Input) -> Field {
    Field { label, help, input }
}

use Input::*;
const FAMILY: Field = field(
    "IP family",
    "Select the IPv4 or IPv6 protocol family for this operation.",
    Choice(&[("4", "IPv4"), ("6", "IPv6")]),
);
const TOGGLE: Input = Choice(&[("1", "Enabled"), ("0", "Disabled")]);
const LINK: Field = field(
    "Interface",
    "Type the interface name or choose one from the active namespace.",
    Interface,
);
const OPTIONAL_LINK: Field = field(
    "Interface · optional",
    "Choose an output interface, or leave empty when the kernel can infer it.",
    Interface,
);
const BRIDGE: Field = field(
    "Bridge",
    "Choose a bridge from the active namespace or type its name.",
    Bridge,
);
const LINK_NAME: Field = field(
    "Interface name",
    "Enter the new Linux interface name, up to 15 bytes.",
    Text,
);
const CIDR: Field = field(
    "CIDR address",
    "Enter an address and prefix length, such as 192.0.2.10/24 or fd00::10/64.",
    Text,
);
const TABLE: Field = field(
    "Table",
    "Enter a routing table name such as main, or a numeric table ID.",
    Text,
);
const ROUTE_FIELDS: &[Field] = &[
    FAMILY,
    field(
        "Destination",
        "Enter a destination CIDR, or default for the selected family.",
        Text,
    ),
    field(
        "Gateway · optional",
        "Enter the next-hop IP. Leave empty for a directly connected route.",
        Text,
    ),
    OPTIONAL_LINK,
    field(
        "Table · optional",
        "Leave empty for the main table, or enter a table name or ID.",
        Text,
    ),
    field(
        "Metric · optional",
        "Enter a route metric. Lower metrics are preferred among otherwise matching routes.",
        Text,
    ),
];
const RULE_FIELDS: &[Field] = &[
    FAMILY,
    field(
        "Priority",
        "Enter the rule priority. Linux evaluates lower numbers first.",
        Text,
    ),
    field(
        "Source selector",
        "Enter a source CIDR, or all to match any source.",
        Text,
    ),
    field(
        "Destination selector",
        "Enter a destination CIDR, or all to match any destination.",
        Text,
    ),
    TABLE,
];

#[derive(Clone)]
pub struct Form {
    pub action: Action,
    pub fields: &'static [Field],
    pub values: Vec<String>,
    pub field: usize,
    pub all_links: bool,
    pub validate_links: bool,
}

impl Form {
    pub fn new(action: Action, scope: &Scope, link: &str) -> Self {
        let ns = scope.name.as_str();
        let bridge = scope
            .links
            .iter()
            .find(|link| link.kind == "bridge")
            .map_or("", |link| link.name.as_str());
        let (fields, values): (&[Field], &[&str]) = match action {
            CreateNamespace => (
                const {
                    &[field(
                        "Namespace name",
                        "Use periods for groups, for example lab.router.wan. Linux stores the full name as one handle.",
                        Text,
                    )]
                },
                &[""],
            ),
            CreateHost => {
                (
                    const {
                        &[field("Host name", "Enter a unique host name. Use periods to place it in a namespace group.", Text)]
                    },
                    &[""],
                )
            }
            DeleteHost => (
                const {
                    &[field(
                        "Host name",
                        "Choose the virtual host to delete.",
                        Host,
                    )]
                },
                &[if scope.host { ns } else { "" }],
            ),
            CreateGroup | DeleteGroup => (
                const {
                    &[field(
                        "Group name",
                        "Separate nesting levels with a period, for example lab.routers.",
                        Text,
                    )]
                },
                &[""],
            ),
            DeleteNamespace => (
                const {
                    &[field("Namespace name", "Choose the named handle to delete. The process namespace has no handle here.", NamedNamespace)]
                },
                &[if scope.current { "" } else { ns }],
            ),
            CreateVeth => (
                const {
                    &[
                        field(
                            "Endpoint name",
                            "Enter the interface name for the first end of the veth pair.",
                            Text,
                        ),
                        field(
                            "Endpoint namespace",
                            "Choose where the first end of the veth pair will be created.",
                            Namespace,
                        ),
                        field(
                            "Peer name",
                            "Enter the interface name for the other end of the pair.",
                            Text,
                        ),
                        field(
                            "Peer namespace",
                            "Choose where the other end of the pair will be created.",
                            Namespace,
                        ),
                    ]
                },
                &[if scope.host { "eth0" } else { "veth-a" }, ns, "veth-b", ns],
            ),
            CreateBridge => (const { &[LINK_NAME] }, &["br0"]),
            CreateDummy => (const { &[LINK_NAME] }, &["dummy0"]),
            CreateVlan => (
                const {
                    &[
                        LINK_NAME,
                        field(
                            "Parent interface",
                            "Select the link that will carry VLAN-tagged traffic.",
                            Interface,
                        ),
                        field("VLAN ID", "Enter an 802.1Q VLAN tag from 1 to 4094.", Text),
                    ]
                },
                &["vlan10", link, "10"],
            ),
            LinkState => (
                const {
                    &[LINK, field("Admin state", "UP permits the interface to transmit. DOWN administratively disables it.", Choice(&[("up", "UP"), ("down", "DOWN")]))]
                },
                &[link, "up"],
            ),
            LinkAlias => {
                (
                    const {
                        &[LINK, field("Alias", "Enter a descriptive label. Leave empty to clear the existing alias.", Text)]
                    },
                    &[link, ""],
                )
            }
            LinkMtu => (
                const {
                    &[LINK, field("MTU bytes", "Enter the maximum transmission unit in bytes. Linux validates device limits.", Text)]
                },
                &[link, "1500"],
            ),
            RenameLink => (
                const {
                    &[
                        LINK,
                        field(
                            "New name",
                            "Enter an unused name of up to 15 bytes in this namespace.",
                            Text,
                        ),
                    ]
                },
                &[link, ""],
            ),
            MoveLink => (
                const {
                    &[
                        LINK,
                        field(
                            "Target namespace",
                            "Choose the namespace that should receive the interface.",
                            Namespace,
                        ),
                    ]
                },
                &[link, ns],
            ),
            DeleteLink | DetachBridge | LinkStats => (const { &[LINK] }, &[link]),
            AttachBridge => (const { &[LINK, BRIDGE] }, &[link, bridge]),
            BridgeStp => (
                const {
                    &[
                        BRIDGE,
                        field(
                            "Spanning tree",
                            "Enable STP to let the bridge detect and avoid forwarding loops.",
                            TOGGLE,
                        ),
                    ]
                },
                &[bridge, "1"],
            ),
            AddAddress | DeleteAddress => (const { &[CIDR, LINK] }, &["", link]),
            AddRoute | ReplaceRoute | DeleteRoute => {
                (ROUTE_FIELDS, &["4", "default", "", link, "", ""])
            }
            AddRule | DeleteRule => (RULE_FIELDS, &["4", "", "all", "all", "main"]),
            Forwarding => (
                const {
                    &[FAMILY, field("Packet forwarding", "Allow or block packet forwarding in this namespace. Changing IPv4 forwarding can reset related IPv4 settings.", TOGGLE)]
                },
                &["4", "1"],
            ),
            Ping => (
                const {
                    &[
                        field(
                            "Destination",
                            "Enter an IP address or hostname to probe from this namespace.",
                            Text,
                        ),
                        field("Packet count", "Send between 1 and 10 packets.", Text),
                    ]
                },
                &["", "3"],
            ),
            RouteLookup => (
                const {
                    &[
                        FAMILY,
                        field(
                            "Destination",
                            "Enter the destination IP address for a kernel lookup.",
                            Text,
                        ),
                        field(
                            "Source · optional",
                            "Supply a source IP to apply source-based routing rules.",
                            Text,
                        ),
                        field(
                            "Input interface · optional",
                            "Choose the interface on which the packet was received.",
                            Interface,
                        ),
                    ]
                },
                &["4", "", "", ""],
            ),
            Neighbors => (
                const {
                    &[
                        FAMILY,
                        field(
                            "Interface · optional",
                            "Leave empty for all neighbor entries, or select an interface.",
                            Interface,
                        ),
                    ]
                },
                &["4", link],
            ),
            Firewall => (const { &[] }, &[]),
        };
        Self {
            action,
            fields,
            values: values.iter().map(|value| value.to_string()).collect(),
            field: 0,
            all_links: false,
            validate_links: false,
        }
    }

    #[cfg(test)]
    pub fn choices(&self, scope: &Scope, scopes: &[Scope]) -> Vec<(String, String)> {
        self.choices_in(scope, &scopes.iter().collect::<Vec<_>>())
    }

    pub fn choices_in(&self, scope: &Scope, scopes: &[&Scope]) -> Vec<(String, String)> {
        let Some(field) = self.fields.get(self.field) else {
            return Vec::new();
        };
        match field.input {
            Text => Vec::new(),
            Choice(choices) => choices
                .iter()
                .map(|(value, label)| (value.to_string(), label.to_string()))
                .collect(),
            Namespace | NamedNamespace | Host => scopes
                .iter()
                .filter(|scope| match field.input {
                    Host => scope.host && !scope.current,
                    NamedNamespace => !scope.current,
                    _ => true,
                })
                .map(|scope| {
                    let label = if scope.current {
                        format!("{} (process)", scope.name)
                    } else if scope.host {
                        format!("{} (host)", scope.name)
                    } else {
                        scope.name.clone()
                    };
                    (scope.name.clone(), label)
                })
                .collect(),
            Interface | Bridge => {
                let candidates: Vec<&Scope> = if self.all_links {
                    scopes.to_vec()
                } else {
                    vec![scope]
                };
                candidates
                    .into_iter()
                    .flat_map(|namespace| {
                        namespace
                            .links
                            .iter()
                            .filter(move |link| {
                                matches!(field.input, Interface) || link.kind == "bridge"
                            })
                            .map(move |link| {
                                if self.all_links {
                                    let value = format!("{}::{}", namespace.name, link.name);
                                    (value, format!("{} · {}", link.name, namespace.name))
                                } else {
                                    (link.name.clone(), link.name.clone())
                                }
                            })
                    })
                    .collect()
            }
        }
    }

    pub fn text_input(&mut self) -> Option<&mut String> {
        self.fields
            .get(self.field)?
            .input
            .is_text()
            .then(|| &mut self.values[self.field])
    }

    #[cfg(test)]
    pub fn build(&self, scope: &Scope, scopes: &[Scope]) -> Result<Vec<String>, String> {
        self.build_in(scope, &scopes.iter().collect::<Vec<_>>())
    }

    pub fn build_in(&self, scope: &Scope, scopes: &[&Scope]) -> Result<Vec<String>, String> {
        self.scoped_arguments(scope, scopes, false)
    }

    pub fn group_edit(&self) -> Option<Result<(&str, bool), String>> {
        let create = match self.action {
            CreateGroup => true,
            DeleteGroup => false,
            _ => return None,
        };
        let name = self.values[0].trim();
        Some(if name.is_empty() {
            Err("Group name is required".into())
        } else {
            crate::namespaces::validate_folder(name).map(|()| (name, create))
        })
    }

    #[cfg(test)]
    pub fn preview(&self, scope: &Scope, scopes: &[Scope]) -> (String, Option<String>) {
        self.preview_in(scope, &scopes.iter().collect::<Vec<_>>())
    }

    pub fn preview_in(&self, scope: &Scope, scopes: &[&Scope]) -> (String, Option<String>) {
        match self.build_in(scope, scopes) {
            Ok(args) => (shell_words::join(&args), None),
            Err(error) => {
                let draft = self
                    .scoped_arguments(scope, scopes, true)
                    .map(|args| shell_words::join(&args))
                    .unwrap_or_default();
                (draft, Some(error))
            }
        }
    }

    fn scoped_arguments(
        &self,
        scope: &Scope,
        scopes: &[&Scope],
        draft: bool,
    ) -> Result<Vec<String>, String> {
        if self.action == DeleteNamespace
            && !draft
            && !scopes
                .iter()
                .any(|s| !s.current && s.name == self.values[0])
        {
            return Err("Choose an existing namespace in scope".into());
        }
        if self.action == DeleteHost
            && !draft
            && !scopes
                .iter()
                .any(|s| s.host && !s.current && s.name == self.values[0])
        {
            return Err("Choose an existing host in scope".into());
        }
        if matches!(
            self.action,
            CreateNamespace | CreateHost | CreateGroup | DeleteGroup
        ) {
            return self.arguments(scope, scopes, draft);
        }
        if scopes.is_empty() && !draft {
            return Err("No namespaces in scope".into());
        }
        if !self.all_links {
            if self.validate_links && !draft {
                for (field, value) in self.fields.iter().zip(&self.values) {
                    if matches!(field.input, Interface | Bridge)
                        && !value.is_empty()
                        && !scope.links.iter().any(|link| {
                            link.name == *value
                                && (matches!(field.input, Interface) || link.kind == "bridge")
                        })
                    {
                        return Err(format!("Choose an in-scope {}", field.label.to_lowercase()));
                    }
                }
            }
            return self.arguments(scope, scopes, draft);
        }
        let mut form = self.clone();
        form.all_links = false;
        let mut selected_scope: Option<&Scope> = None;
        for (index, field) in self.fields.iter().enumerate() {
            if !matches!(field.input, Interface | Bridge) || self.values[index].is_empty() {
                continue;
            }
            let value = &self.values[index];
            let found = scopes.iter().find_map(|s| {
                s.links
                    .iter()
                    .find(|l| {
                        format!("{}::{}", s.name, l.name) == *value
                            && (matches!(field.input, Interface) || l.kind == "bridge")
                    })
                    .map(|l| (s, l))
            });
            if let Some((namespace, link)) = found {
                if selected_scope.is_some_and(|prior| prior.name != namespace.name) {
                    return Err("Choose interfaces in the same namespace".into());
                }
                selected_scope = Some(*namespace);
                form.values[index] = link.name.clone();
            } else if !draft {
                return Err(format!("Choose an in-scope {}", field.label.to_lowercase()));
            }
        }
        let namespace = selected_scope.unwrap_or(scope);
        if !scopes.iter().any(|s| s.name == namespace.name) && !draft {
            return Err("Choose an in-scope namespace".into());
        }
        form.arguments(namespace, scopes, draft)
    }

    fn arguments(
        &self,
        scope: &Scope,
        scopes: &[&Scope],
        draft: bool,
    ) -> Result<Vec<String>, String> {
        let v = &self.values;
        let nonempty = |i: usize| {
            if v[i].trim().is_empty() {
                let label = self.fields[i].label;
                if draft {
                    Ok(format!("<{}>", label.to_lowercase().replace(' ', "-")))
                } else {
                    Err(format!("{label} is required"))
                }
            } else {
                Ok(v[i].trim().to_string())
            }
        };
        let numeric = |i, bounds, label| {
            let value = nonempty(i)?;
            if draft {
                Ok(value)
            } else {
                number(&value, bounds, label).map(|value| value.to_string())
            }
        };
        let a = match self.action {
            CreateGroup | DeleteGroup => {
                return Err("Namespace groups are managed in the workspace".into())
            }
            CreateNamespace | CreateHost | DeleteNamespace | DeleteHost => vec![
                "ip".into(),
                "netns".into(),
                if matches!(self.action, CreateNamespace | CreateHost) {
                    "add"
                } else {
                    "delete"
                }
                .into(),
                nonempty(0)?,
            ],
            CreateVeth => {
                let mut a = vec![
                    "ip".into(),
                    "link".into(),
                    "add".into(),
                    "name".into(),
                    nonempty(0)?,
                ];
                for (i, is_first) in [(1, true), (3, false)] {
                    if !is_first {
                        a.extend([
                            "type".into(),
                            "veth".into(),
                            "peer".into(),
                            "name".into(),
                            nonempty(2)?,
                        ]);
                    }
                    let n = nonempty(i)?;
                    let target = scopes.iter().find(|s| s.name == n);
                    if target.is_none() && !draft {
                        return Err(format!("Unknown namespace: {n}"));
                    }
                    if target.is_none_or(|target| !target.current) {
                        a.extend(["netns".into(), n]);
                    }
                }
                a
            }
            LinkState => {
                let state = choose(&v[1], &["up", "down"])?;
                system::scoped(scope, &["link", "set", "dev", &nonempty(0)?, state])
            }
            LinkMtu => {
                let mtu = numeric(1, 1..=u32::MAX, "MTU")?;
                system::scoped(scope, &["link", "set", "dev", &nonempty(0)?, "mtu", &mtu])
            }
            RenameLink => system::scoped(
                scope,
                &["link", "set", "dev", &nonempty(0)?, "name", &nonempty(1)?],
            ),
            MoveLink => {
                let target = nonempty(1)?;
                let destination = scopes.iter().find(|candidate| candidate.name == target);
                if !draft {
                    if destination.is_none() {
                        return Err("Choose an existing target namespace".into());
                    }
                    if target == scope.name {
                        return Err("Choose a different target namespace".into());
                    }
                }
                let target = if destination.is_some_and(|destination| destination.current) {
                    format!("/proc/{}/ns/net", std::process::id())
                } else {
                    target
                };
                system::scoped(
                    scope,
                    &["link", "set", "dev", &nonempty(0)?, "netns", &target],
                )
            }
            DeleteLink => system::scoped(scope, &["link", "delete", "dev", &nonempty(0)?]),
            LinkAlias => system::scoped(
                scope,
                &["link", "set", "dev", &nonempty(0)?, "alias", &v[1]],
            ),
            CreateBridge | CreateDummy => system::scoped(
                scope,
                &[
                    "link",
                    "add",
                    "name",
                    &nonempty(0)?,
                    "type",
                    if self.action == CreateBridge {
                        "bridge"
                    } else {
                        "dummy"
                    },
                ],
            ),
            CreateVlan => {
                let id = numeric(2, 1..=4094, "VLAN ID")?;
                system::scoped(
                    scope,
                    &[
                        "link",
                        "add",
                        "link",
                        &nonempty(1)?,
                        "name",
                        &nonempty(0)?,
                        "type",
                        "vlan",
                        "id",
                        &id,
                    ],
                )
            }
            BridgeStp => {
                let state = choose(&v[1], &["0", "1"])?;
                system::scoped(
                    scope,
                    &[
                        "link",
                        "set",
                        "dev",
                        &nonempty(0)?,
                        "type",
                        "bridge",
                        "stp_state",
                        state,
                    ],
                )
            }
            AttachBridge => system::scoped(
                scope,
                &["link", "set", "dev", &nonempty(0)?, "master", &nonempty(1)?],
            ),
            DetachBridge => {
                system::scoped(scope, &["link", "set", "dev", &nonempty(0)?, "nomaster"])
            }
            AddAddress | DeleteAddress => system::scoped(
                scope,
                &[
                    "address",
                    if self.action == AddAddress {
                        "add"
                    } else {
                        "delete"
                    },
                    &nonempty(0)?,
                    "dev",
                    &nonempty(1)?,
                ],
            ),
            AddRoute | ReplaceRoute | DeleteRoute => {
                let family = family(&v[0])?;
                let mut a = system::scoped(
                    scope,
                    &[
                        family,
                        "route",
                        match self.action {
                            AddRoute => "add",
                            ReplaceRoute => "replace",
                            _ => "delete",
                        },
                        &nonempty(1)?,
                    ],
                );
                for (i, key) in [(2, "via"), (3, "dev"), (4, "table")] {
                    if !v[i].trim().is_empty() {
                        a.extend([key.into(), v[i].trim().into()]);
                    }
                }
                if !v[5].trim().is_empty() {
                    let metric = numeric(5, 0..=u32::MAX, "Metric")?;
                    a.extend(["metric".into(), metric]);
                }
                a
            }
            AddRule | DeleteRule => {
                let family = family(&v[0])?;
                let priority = nonempty(1)?;
                if !draft && !priority.chars().all(|c| c.is_ascii_digit()) {
                    return Err("Priority must be numeric".into());
                }
                let from = nonempty(2)?;
                let to = nonempty(3)?;
                let table = nonempty(4)?;
                if self.action == DeleteRule && !draft {
                    let matches: Vec<_> = scope
                        .rules
                        .iter()
                        .filter(|r| {
                            r["_family"].as_str() == Some(family)
                                && r["priority"]
                                    .as_u64()
                                    .is_some_and(|n| n.to_string() == priority)
                        })
                        .collect();
                    if matches.len() != 1 {
                        return Err(format!("Delete requires exactly one {family} rule at priority {priority}; refresh or use the command bar for duplicates"));
                    }
                    let rule = matches[0];
                    if rule.as_object().is_some_and(|o| {
                        o.keys().any(|k| {
                            ![
                                "_family", "priority", "src", "dst", "srclen", "dstlen", "table",
                            ]
                            .contains(&k.as_str())
                        })
                    }) {
                        return Err("Rule has selectors this form cannot represent; inspect it and use the command bar".into());
                    }
                    let actual_table = rule["table"]
                        .as_str()
                        .map(str::to_string)
                        .or_else(|| rule["table"].as_u64().map(|n| n.to_string()))
                        .unwrap_or_default();
                    if crate::routing::rule_selector(rule, "src", "srclen") != from
                        || crate::routing::rule_selector(rule, "dst", "dstlen") != to
                        || actual_table != table
                    {
                        return Err("Rule selectors must match the inspected rule exactly".into());
                    }
                }
                system::scoped(
                    scope,
                    &[
                        family,
                        "rule",
                        if self.action == AddRule {
                            "add"
                        } else {
                            "delete"
                        },
                        "priority",
                        &priority,
                        "from",
                        &from,
                        "to",
                        &to,
                        "table",
                        &table,
                    ],
                )
            }
            Forwarding => {
                let key = if family(&v[0])? == "-4" {
                    "net.ipv4.ip_forward"
                } else {
                    "net.ipv6.conf.all.forwarding"
                };
                let state = choose(&v[1], &["0", "1"])?;
                system::command(scope, &format!("sysctl -w {key}={state}"))?
            }
            Neighbors => {
                let mut args = system::scoped(scope, &[family(&v[0])?, "neigh", "show"]);
                if !v[1].trim().is_empty() {
                    args.extend(["dev".into(), v[1].trim().into()]);
                }
                args
            }
            LinkStats => system::scoped(scope, &["-s", "link", "show", "dev", &nonempty(0)?]),
            Firewall => system::command(scope, "nft list ruleset")?,
            Ping => {
                let count = numeric(1, 1..=10, "Packet count")?;
                system::command(
                    scope,
                    &format!(
                        "ping -n -c {count} -W 2 -- {}",
                        shell_words::quote(&nonempty(0)?)
                    ),
                )?
            }
            RouteLookup => {
                let family = family(&v[0])?;
                let mut a = system::scoped(scope, &[family, "route", "get", &nonempty(1)?]);
                for (i, k) in [(2, "from"), (3, "iif")] {
                    if !v[i].trim().is_empty() {
                        a.extend([k.into(), v[i].trim().into()]);
                    }
                }
                a
            }
        };
        if a.iter().any(|x| x.contains('\0')) {
            return Err("NUL is not allowed".into());
        }
        if self.action == CreateHost && !draft {
            crate::namespaces::validate_folder(&a[3])?;
        }
        Ok(a)
    }
}
fn family(s: &str) -> Result<&'static str, String> {
    match s.trim() {
        "4" => Ok("-4"),
        "6" => Ok("-6"),
        _ => Err("Family must be 4 or 6".into()),
    }
}
fn choose<'a>(value: &'a str, allowed: &[&str]) -> Result<&'a str, String> {
    allowed
        .contains(&value)
        .then_some(value)
        .ok_or_else(|| "Select one of the available options".into())
}

fn number(value: &str, bounds: std::ops::RangeInclusive<u32>, label: &str) -> Result<u32, String> {
    let result = value
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|number| bounds.contains(number));
    result.ok_or_else(|| {
        format!(
            "{label} must be between {} and {}",
            bounds.start(),
            bounds.end()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_shows_incomplete_fields_and_matches_executable_arguments_when_ready() {
        let scope = Scope {
            name: "lab".into(),
            ..Scope::default()
        };
        let scopes = std::slice::from_ref(&scope);
        let mut form = Form::new(LinkMtu, &scope, "");
        let (draft, error) = form.preview(&scope, scopes);
        assert!(draft.contains("<interface>"));
        assert_eq!(error.as_deref(), Some("Interface is required"));
        assert!(form.build(&scope, scopes).is_err());

        form.values[0] = "v0".into();
        form.values[1] = "14x".into();
        let (draft, error) = form.preview(&scope, scopes);
        assert!(draft.ends_with("mtu 14x"));
        assert!(error.is_some());

        form.values[1] = "1450".into();
        assert_eq!(
            form.preview(&scope, scopes),
            (shell_words::join(form.build(&scope, scopes).unwrap()), None)
        );
    }

    #[test]
    fn builds_toggles_and_route_options_as_native_argv() {
        let scope = Scope {
            name: "lab".into(),
            ..Scope::default()
        };
        let scopes = std::slice::from_ref(&scope);
        let mut state = Form::new(LinkState, &scope, "v0");
        state.values[1] = "down".into();
        assert_eq!(
            state.build(&scope, scopes).unwrap(),
            ["ip", "-n", "lab", "link", "set", "dev", "v0", "down"]
        );
        let mut route = Form::new(ReplaceRoute, &scope, "v0");
        route.values[1] = "192.0.2.0/24".into();
        route.values[4] = "123".into();
        route.values[5] = "20".into();
        assert_eq!(
            route.build(&scope, scopes).unwrap(),
            [
                "ip",
                "-n",
                "lab",
                "-4",
                "route",
                "replace",
                "192.0.2.0/24",
                "dev",
                "v0",
                "table",
                "123",
                "metric",
                "20"
            ]
        );
        let vlan = Form::new(CreateVlan, &scope, "v0");
        assert_eq!(
            vlan.build(&scope, scopes).unwrap(),
            [
                "ip", "-n", "lab", "link", "add", "link", "v0", "name", "vlan10", "type", "vlan",
                "id", "10"
            ]
        );
    }

    #[test]
    fn veth_args() {
        let s = Scope {
            name: "current".into(),
            current: true,
            ..Default::default()
        };
        let b = Scope {
            name: "blue".into(),
            ..Default::default()
        };
        let mut f = Form::new(CreateVeth, &s, "");
        f.values[3] = "blue".into();
        assert_eq!(
            f.build(&s, &[s.clone(), b]).unwrap(),
            vec![
                "ip", "link", "add", "name", "veth-a", "type", "veth", "peer", "name", "veth-b",
                "netns", "blue"
            ]
        );
    }
    #[test]
    fn rule_requires_selector() {
        let s = Scope::default();
        let f = Form::new(DeleteRule, &s, "");
        assert!(f.build(&s, std::slice::from_ref(&s)).is_err());
    }
    #[test]
    fn rule_delete_rejects_wildcards_duplicates_and_extra_selectors() {
        use serde_json::json;
        let mut s = Scope {
            name: "current".into(),
            current: true,
            ..Default::default()
        };
        s.rules
            .push(json!({"_family":"-4","priority":101,"src":"192.0.2.0/24","table":"124"}));
        let mut f = Form::new(DeleteRule, &s, "");
        f.values[1] = "101".into();
        f.values[4] = "124".into();
        assert!(f.build(&s, std::slice::from_ref(&s)).is_err());
        f.values[2] = "192.0.2.0/24".into();
        assert!(f.build(&s, std::slice::from_ref(&s)).is_ok());
        s.rules.push(s.rules[0].clone());
        assert!(f.build(&s, std::slice::from_ref(&s)).is_err());
        s.rules.pop();
        s.rules[0]["fwmark"] = json!("0x1");
        assert!(f.build(&s, std::slice::from_ref(&s)).is_err());
    }
}

#[cfg(test)]
#[path = "action_tests.rs"]
mod coverage;
