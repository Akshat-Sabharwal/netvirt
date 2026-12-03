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

Open the **Namespace** picker with `n` or click it in the top bar. **Tour** (`t`) walks through building and testing a two-namespace lab. **Keys** (`?`) lists shortcuts.

**Topology** places interface nodes inside namespace frames. The line legend distinguishes veth pairs, bridge ports, VLAN parents, and other master attachments. Click a namespace, interface, or connection to open its details in **Inspector**. Press `2` for routes, `3` for rules, or browse them in **Network Explorer**.

Use **Scope** next to the Topology title to choose a namespace or group. You can also select a frame and press `f` or `Enter`. In a scoped canvas, descendant namespaces appear as separate blocks and observed links connect them. Blocks also show clickable counts for addresses (`IP`), routes (`RT`), and policy rules (`RP`). You can inspect a child without leaving the parent scope. Choose **All namespaces** in the dropdown or press `Backspace` to return to the overview. The navbar's **Namespace** picker selects the command namespace. `Shift+Enter` in that picker also changes the canvas scope in terminals that support the chord.

Drag the canvas, use the arrow keys, or scroll to pan. Hold `Shift` while scrolling to pan sideways. The zoom buttons, `+` / `−`, or `Ctrl` + scroll step between 10% and 100%. Blocks and the space between them shrink as you zoom out. Summary badges disappear below 90%, interface names become state markers below 50%, and below 30% the canvas shows namespace names and connections, with markers at the link endpoints. **Fit** (`0`) frames the visible scope at the largest level that fits. Use `[` / `]` to select objects by keyboard and `Home` to bring the active namespace into view.

Use periods in namespace names to build groups. For example, `lab.router.wan` appears inside `lab` and `router` in the namespace picker, Network Explorer, and Topology. If the `lab.router` handle exists, its interfaces and its child names appear in the same frame. Otherwise, `router` is a visual group. Use the full dotted name for `ip netns` commands.

Use **Create → Namespace → Create namespace group** to create an empty directory-like group. Groups are workspace metadata saved under `/var/lib/vis-virt-net/groups`. Select the group in the namespace picker to focus it. The create form pre-fills that group's dotted prefix for new namespaces and groups. **Remove namespace group** removes the saved marker. Child namespace names can still imply the group.

Click a route marked `↗` in Inspector to open its details and reveal it in Network Explorer. Topology highlights the route's output interfaces and their connections. Moving dots on connections indicate activity inferred from sampled interface counters. Veth activity uses both endpoints, and bridge or VLAN activity uses the attached port or VLAN device.

The Traffic pane shows individual packets from the scope journal or an interface capture.

Press `e` or click **Export** to save JSON. The default path is `network-export.json`. Edit it (or press `Ctrl-U` to clear it), press `Tab` to choose global inventory, the current topology scope, the selected object, or scoped counter activity, and press `Enter` to write. Scoped exports include the selected namespace or group and descendants. In All namespaces view they use the active namespace. Counter activity includes connections with at least one endpoint in scope. Files are created with restricted permissions and existing paths are never overwritten.

**Network Explorer** is the expandable list of interfaces, routes, and policy rules for the active namespace. Use `←` and `→` to collapse or expand a section and `Enter` to follow a peer or route to its interface. Press `j` to toggle raw JSON in Inspector. Interface state is green for `UP`, red for `DOWN`, and neutral when undetermined. IP addresses and prefixes are cyan, gateways (`via`) are magenta, and interface fields such as `dev` are blue.

Use **+ Add** or `P` to choose a view to add, and **× Close** or `X` to close a pane. Click a title or press `p` to change the view in that slot. Drag a pane by its title or grip. Drop on another title or inside a pane to swap positions. Drop along an edge or divider to dock when space allows. Hold `Shift` to swap anywhere on the target. When only one pane is visible, dragging opens a list of destinations. Press `Esc` to cancel.

Press `M` to move the focused pane with the keyboard. Use `Tab` or `Shift+Tab` to choose a destination, use the arrows to pick a docking edge or `Space` to swap, then press `Enter` to apply. `Esc` cancels.

Drag the divider between panes to resize that split. **Alt + arrows** moves the nearest divider on that axis. Panes keep enough room for their contents and share the available space. **Layout** (`L`) offers Grid, Side by side, Stacked, and a reset to the original workspace. Use `Z` to maximize or restore the focused pane, and `Tab` or `Shift+Tab` to cycle focus.

When the terminal shrinks, a temporary compact layout takes over. On very small terminals, `Tab` switches between full-size panes. Widen the terminal to recover your arrangement. The live app saves pane arrangement and divider sizes to `/var/lib/vis-virt-net/layout.json`.

Namespace registry changes and kernel notifications for links, addresses, routes, and rules trigger a background inventory refresh. A roughly one-second poll covers changes without a notification. `r` requests a refresh. `q` or `Ctrl-C` quits.

Use the bottom operation tiles or their shortcuts. Each tile shows its icon, shortcut, and a short description. **Create** `c`, **Add** `a`, **Set** `s`, **Connect** `w`, **Remove** `d`, and **Inspect** `i` open the resource picker directly. Choose a resource and an action. Edit values inline in **Options**. `Tab` completes a partial value or moves on. `Ctrl-Space` cycles available values, and `↑` / `↓` always moves between fields. Click a choice or cycle it with `←` / `→`. Type into text fields and use `Ctrl-U` to clear them. The preview below the modal updates with each edit. Press `Enter` or click **Run** to submit. `Esc` goes back.

Submitting a guided action or native command returns to the workspace and briefly shows its completion status. Press `4` or click **Output** in the toolbar to see the last result.

With a topology scope selected, namespace choices stay inside that scope. Selecting an interface uses its namespace for guided actions. Click empty canvas space to clear the selection and choose interfaces by name and namespace from across the scope. To assign an IP to a veth endpoint, select the endpoint or its connection and choose **Add → IP address → Add address**. The preview shows the endpoint and namespace that will receive the address.

Use **Create** for namespaces, bridges, veth pairs, dummy links, and VLAN interfaces. Use **Set** for link state, aliases, MTU, renaming, bridge spanning tree, route replacement, or IP forwarding. **Connect** attaches interfaces to bridges or moves them across namespaces. **Inspect** includes ping, route lookup, neighbor caches, link counters, and the nftables ruleset.

`:` opens the native command bar. Use `Tab` to complete commands, options, and scoped names. Press `Tab` again to cycle matches. It parses quoted arguments and passes them directly to `ip`, `bridge`, `tc`, `nft`, `ping`, `ping6`, or `sysctl`. Commands use the selected namespace by default. Explicit `ip -n NAME` overrides that scope, and registry commands such as `ip netns add` operate globally. The command preview shows the resolved namespace before you press `Enter`. Use Ping to measure reachability and Route lookup to see the kernel's routing decision. For a router namespace, the scoped command `sysctl -w net.ipv4.ip_forward=1` enables IPv4 forwarding.

## Packet capture and history

**Traffic** (`F7`) opens the scope journal beside the network views. Recording follows the topology scope by default, including descendants or all namespaces when Topology shows All. Use **Scope** or `g` inside Traffic to override it, or choose **Follow topology** to link the scopes again. Selecting a component narrows the journal view and export to that component within the scope. Click empty topology space to return to the full scope. Recording continues across the scope as you change selection.

- The append-only journal is stored at `/var/lib/vis-virt-net/packet-journal.jsonl`. It survives app restarts. It pauses at 64 MiB and preserves the existing file. To resume after it fills, move or archive the file, then reopen the app or press `F2` in the journal.
- Use `/`, `F3`, and `F4` in the journal to filter, sort, and export. The browser keeps a recent window of matching records, while export checks the full saved journal for that scope, including past entries from descendants that have since disappeared.
- `F2` in the journal pauses or resumes recording. Start with `--no-journal` to keep it paused at launch. Scope capture uses [tcpdump's Linux cooked v2 format](https://github.com/the-tcpdump-group/tcpdump-htdocs/blob/master/linktypes/LINKTYPE_LINUX_SLL2.html). One packet can produce separate records at multiple interfaces.

Select an interface or connection, then switch Traffic to **Capture** with `F6` or the pane’s Capture button. Press `F2` to start or stop capture on that interface. Closing the browser leaves an active capture running. The app retains up to 10,000 packets or 16 MiB of captured frame data in memory for the session and shows how many records it skipped or evicted.

- Use `↑` and `↓` to select records and `Enter` for details. The detail view includes decoded headers and captured bytes. Use `↑` and `↓` to page through the bytes and `Tab` to toggle the headers.
- Press `/` to edit the filter, `Tab` to complete keys or values, and `Enter` to return to the list. Example: `type=TCP from=lab.blue/eth0 to=192.0.2.2 after=2026-12-03 before=2026-12-04`. Sender and receiver filters also match IPs, MAC addresses, and ports. Use `direction=in` or `direction=out` to match the capture direction and `observed=` to select the capture interface. Dates and ISO timestamps such as `2026-12-03T08:00:00Z` use UTC. `after` includes the given time, while `before` excludes it.
- Use `F3` to cycle through newest, oldest, sender, receiver, and protocol. Click **Export** in Traffic or press `F4` to save the filtered and sorted records as JSON. Edit the destination, use `Tab` to complete the path, and press `Enter`. Each record includes UTC time, capture point, direction, lengths, decoded metadata where available, and the captured frame as `frame_hex`.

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
