# vis-virt-net

A Linux terminal workspace for inspecting and building virtual networks with native iproute2 tools. Browse the live topology, configure links and routing, and inspect the underlying kernel attributes.

## Run

The app requires a recent stable Rust toolchain and Linux `iproute2` for `ip`. The Ping action uses the system's `ping` executable. Packet capture uses `tcpdump`.

```sh
cargo build --release --locked
sudo ./target/release/vis-virt-net
sudo ./target/release/vis-virt-net --demo
sudo ./target/release/vis-virt-net --snapshot
```

Root privileges are required at startup. Passing `--sudo` to the binary invokes sudo before opening the workspace, using your existing sudo policy. Pass `--namespace NAME` to select a namespace at startup. The inspector shows permission errors per namespace. Commands use closed stdin, a 25-second deadline, and bounded output.

## Controls

Open the **Namespace** picker with `n` or click it in the top bar. **Guides** (`F1`) is a full-screen reference for the workspace, panes, actions, and common workflows. Press `p` in Guides to keep it open as a pane. **Keys** (`?`) lists shortcuts by section.

**Topology** places interface nodes inside namespace frames. The line legend distinguishes veth pairs, bridge ports, VLAN parents, and other master attachments. Click a namespace, interface, or connection to open its details in **Inspector**. Press `2` for routes, `3` for rules, or browse them in **Network Explorer**.

Use **Scope** or `g` in a network pane to choose a namespace or group. By default, that choice updates all linked panes. Press `Space` in the picker to switch to **This pane only**, or choose **Follow shared scope** to rejoin the workspace. The navbar's **Namespace** picker also sets the shared scope.

In Topology, select a frame and press `f` or `Enter` to focus it. Scoped descendants appear as separate connected blocks. You can inspect a child while keeping its parent in scope. Blocks show clickable counts for addresses (`IP`), routes (`RT`), and policy rules (`RP`). Choose **All namespaces** or press `Backspace` in Topology to return to the overview.

Drag the canvas, use the arrow keys, or scroll to pan. Hold `Shift` while scrolling to pan sideways. The zoom buttons, `+` / `−`, or `Ctrl` + scroll step between 10% and 100%. Blocks and the space between them shrink as you zoom out. Summary badges disappear below 90%, interface names become state markers below 50%, and below 30% the canvas shows namespace names and connections, with markers at the link endpoints. **Fit** (`0`) frames the visible scope at the largest level that fits. Use `[` / `]` to select objects by keyboard and `Home` to bring the active namespace into view.

Use periods in namespace names to build groups. For example, `lab.router.wan` appears inside `lab` and `router` in the namespace picker, Network Explorer, and Topology. If the `lab.router` handle exists, its interfaces and its child names appear in the same frame. Otherwise, `router` is a visual group. Use the full dotted name for `ip netns` commands.

Use **Create → Namespace → Create namespace group** to create an empty directory-like group. Groups are workspace metadata saved under `/var/lib/vis-virt-net/groups`. Select the group in the namespace picker to focus it. The create form pre-fills that group's dotted prefix for new namespaces and groups. **Remove namespace group** removes the saved marker. Child namespace names can still imply the group.

Click a route marked `↗` in Inspector to open its details and reveal it in Network Explorer. Topology highlights the route's output interfaces and their connections. Moving dots on connections indicate activity inferred from sampled interface counters. Veth activity uses both endpoints, and bridge or VLAN activity uses the attached port or VLAN device.

The Traffic pane shows packets from automatic history or a manual interface capture.

Open **Export** or press `F4` in Traffic to save inventory, counter activity, or packets. Choose the export type with the arrow keys, edit the path, and press `Enter`. `Tab` completes the path and `Ctrl-U` clears it. Scoped inventory includes descendants. Counter activity includes connections with at least one endpoint in scope. Exports create new files with restricted permissions.

**Network Explorer** is the expandable list of interfaces, routes, and policy rules for the active namespace. Use `←` and `→` to collapse or expand a section and `Enter` to follow a peer or route to its interface. Press `j` to toggle raw JSON in Inspector. Interface state is green for `UP`, red for `DOWN`, and neutral when undetermined. IP addresses and prefixes are cyan, gateways (`via`) are magenta, and interface fields such as `dev` are blue.

Use **[+]** or `P` to add a view, and **[×]** or `X` to close a pane. Click a title or press `p` to change the view in that slot. Drag a pane by its title or grip. Drop on another title or inside a pane to swap positions. Drop along an edge or divider to dock when space allows. Hold `Shift` to swap anywhere on the target. When only one pane is visible, dragging opens a list of destinations. Press `Esc` to cancel.

Press `M` to move the focused pane with the keyboard. Use `Tab` or `Shift+Tab` to choose a destination, use the arrows to pick a docking edge or `Space` to swap, then press `Enter` to apply. `Esc` cancels.

Drag a pane’s right or bottom divider to resize it. Its left or top edge stays fixed. Panes beyond the divider slide along the same row or column, with the farthest panes giving up space first. **Alt + arrows** moves the nearest divider on that axis. **Layout** (`L`) offers Grid, Side by side, Stacked, and a reset to the original workspace. Use `Z` to maximize or restore the focused pane, and `Tab` or `Shift+Tab` to cycle focus.

When the terminal shrinks, a temporary compact layout takes over. On very small terminals, `Tab` switches between full-size panes. Widen the terminal to recover your arrangement. The live app saves pane arrangement and divider sizes to `/var/lib/vis-virt-net/layout.json`.

Namespace registry changes and kernel notifications for links, addresses, routes, and rules trigger a background inventory refresh. A roughly one-second poll covers changes without a notification. `r` requests a refresh. `q` or `Ctrl-C` quits.

Use the bottom operation tiles or their shortcuts. Each tile shows its icon, shortcut, and a short description. **Create** `c`, **Add** `a`, **Set** `s`, **Connect** `w`, **Remove** `d`, and **Inspect** `i` open the resource picker directly. Choose a resource and an action. Edit values inline in **Options**. `Tab` cycles completion suggestions. Use `↑` and `↓` to move between fields. Click a choice or cycle it with `←` / `→`. Type into text fields and use `Ctrl-U` to clear them. The preview below the modal updates with each edit. Press `Enter` or click **Run** to submit. `Esc` goes back.

Submitting a guided action or native command returns to the workspace and briefly shows its completion status. Press `4` or choose **Command output** in the pane picker to view the last result alongside Inspector.

With a topology scope selected, namespace choices stay inside that scope. Selecting an interface uses its namespace for guided actions. Click empty canvas space to clear the selection and choose interfaces by name and namespace from across the scope. To assign an IP to a veth endpoint, select the endpoint or its connection and choose **Add → IP address → Add address**. The preview shows the endpoint and namespace that will receive the address.

Use **Create** for namespaces, bridges, veth pairs, dummy links, and VLAN interfaces. Use **Set** for link state, aliases, MTU, renaming, bridge spanning tree, route replacement, or IP forwarding. **Connect** attaches interfaces to bridges or moves them across namespaces. **Inspect** includes ping, route lookup, neighbor caches, link counters, and the nftables ruleset.

`:` opens the native command bar. Use the arrow keys and `Tab` to select and complete an item from the suggestions, or click an item. The bar parses quoted arguments and passes them directly to `ip`, `bridge`, `tc`, `nft`, `ping`, `ping6`, or `sysctl`. Commands use the focused pane's scope by default. Explicit `ip -n NAME` overrides that scope, and registry commands such as `ip netns add` operate globally. The command preview shows the resolved namespace before you press `Enter`. Use Ping to measure reachability and Route lookup to see the kernel's routing decision. For a router namespace, the scoped command `sysctl -w net.ipv4.ip_forward=1` enables IPv4 forwarding.

## Packet capture and history

**Traffic** (`F7`) opens packet history. Live recording is on by default. It covers the shared scope and any independent Traffic scope. The list follows the selected component within scope. Press `v` for the whole scope, or click empty canvas space to clear the selection.

- Packet history is append-only and stored in `/var/lib/vis-virt-net/packet-history.jsonl`. Existing installations continue using their recorded file. The recording has no application file-size limit. Press `F2` to pause or resume it, or start with `--no-recording`.
- Manual capture (`F6`) records both directions of a selected interface. Use `F2` to start or stop it. The two in-memory packet caches together are capped at about 1 GiB. They clear every four hours and at exit. Recorded history and exports stay on disk.
- Press `/` for guided filters or `F5` for filter expressions. Use the arrows to change fields, `Tab` to cycle suggestions, `Ctrl-X` to clear the guided form, and `Enter` to apply. Sender and receiver match endpoints, IPs, MAC addresses, and ports. Time fields use UTC and accept dates or ISO timestamps. The lower time bound is inclusive and the upper bound is exclusive. `F3` changes the sort.
- Press `Enter` on a packet to open its summary. `Tab` switches to the hex view, which fills the pane and includes ASCII in wider panes. Arrows or Page Up/Down page through bytes. `Esc` returns to the list.
- Press `F4` in Traffic for export. **Filtered packets** uses the active scope, selection, filter, and sort, including on-disk history. **Packet history archive** copies the full recording as JSON Lines without changing the active file. Each packet record includes its UTC time, capture point, direction, lengths, decoded metadata where available, and captured bytes as `frame_hex`.

Packets are observations at one Linux capture point. For veth pairs, the opposite endpoint is labeled from the known topology. Kernel drops, capture queue drops, and history eviction can leave gaps. Captured frame bytes can contain sensitive data.

## Example lab

1. Create namespace `blue` with Create → Namespace → Create namespace. The workspace switches to `blue` after creation.
2. Create a veth pair, choosing the process namespace for one endpoint and `blue` for the other. Select each namespace and set its endpoint up. Add addresses such as `10.42.0.1/24` and `10.42.0.2/24` to the respective interfaces.
3. From `blue`, use Ping to test `10.42.0.1`. Use Route lookup to inspect a route decision. Add a route or an IPv4/IPv6 policy rule with the corresponding action. The rule form accepts priority, source, destination, and table.
4. Delete the namespace or links when finished. Deleting the active namespace switches back to the app process's namespace, shown as `current` by default. Namespace deletion removes the named handle. Processes that hold the namespace can keep it alive.

Linux network namespaces are flat. Inventory covers the process's current namespace and named handles in the `ip netns` registry. A veth edge requires reciprocal peer evidence and a compatible namespace ID mapping. Unmapped or ambiguous peers appear as unresolved. Inventory reads links, routes, and rules separately, so concurrent changes can appear at the next refresh. Use `nft list ruleset` in the command bar for firewall policy.

## Tests

Run the Rust test suite on Linux with `cargo test --locked`. It covers action arguments, command execution and validation, topology inference, terminal interaction, and CLI permissions. The tests use fixtures and do not change your network configuration.

For live kernel and terminal coverage, build a test image and run the Docker harness. It requires Python 3, tmux, and Docker. The harness starts a disposable container with its own network namespace and removes it when finished.

```sh
docker build -t vis-virt-net-test - <<'DOCKER'
FROM ubuntu:24.04
RUN apt-get update && apt-get install -y --no-install-recommends iproute2 iputils-ping tcpdump
DOCKER
cargo build --locked
python3 tests/live_linux.py
```

## Code layout

- `system.rs` reads iproute2 JSON and runs bounded native commands.
- `model.rs` describes the inventory and resolves topology edges.
- `actions.rs` defines operations and fields and translates them into native commands. `action_ui.rs` renders the action wizard.
- `diagram.rs` lays out the topology canvas. `explorer.rs` builds the expandable inventory tree.
- `watch.rs` watches the namespace registry and listens to iproute2 network events.
- `inspector.rs` and `routing.rs` format component details.
- `main.rs` handles input and workers. `workspace.rs` manages the pane split, `ui.rs` renders the workspace, and `privilege.rs` invokes sudo.

### Theme

Open **Config** in the toolbar or press `C` to customize the theme. Choose a preset with `1`–`3` or click its name. Select a color role with the arrow keys or by clicking it. Click a swatch, or use left/right to select an RGB channel and `+`/`-` to adjust it. Page Up and Page Down make larger changes. The workspace and color preview update immediately. Press `b` to toggle bold headings and `Esc` to close. Your terminal controls typeface and font size. Root mode saves the palette to `/var/lib/vis-virt-net/theme.json`. Demo mode keeps it for the current session.
