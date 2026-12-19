"""Run the release or debug binary against real iproute2 in a disposable Docker container."""

import argparse
import json
from pathlib import Path
from shlex import join
from subprocess import run
from tempfile import TemporaryDirectory
from time import monotonic, sleep
from unicodedata import east_asian_width


def checked(*args):
    result = run(args, capture_output=True, text=True, timeout=40)
    if result.returncode:
        raise AssertionError(f"{join(args)} failed ({result.returncode})\n{result.stdout}{result.stderr}")
    return result.stdout


class Terminal:
    def __init__(self, socket, args):
        self.prefix = ("tmux", "-S", str(socket), "-f", "/dev/null")
        self.tmux("new-session", "-d", "-s", "test", "-x", "160", "-y", "44", join(args))
        self.tmux("set-option", "remain-on-exit", "on")

    def tmux(self, *args):
        return checked(*self.prefix, *args)

    def keys(self, *keys):
        self.tmux("send-keys", "-t", "test", *keys)

    def text(self, text):
        self.tmux("send-keys", "-t", "test", "-l", "--", text)

    def screen(self):
        return self.tmux("capture-pane", "-p", "-t", "test")

    def expect(self, *needles, timeout=8, absent=()):
        deadline = monotonic() + timeout
        while True:
            screen = self.screen()
            if all(needle in screen for needle in needles) and not any(item in screen for item in absent):
                return screen
            if monotonic() >= deadline:
                raise AssertionError(f"Expected {needles!r}, absent {absent!r}\n{screen}")
            sleep(0.08)

    def escape(self):
        self.keys("Escape")
        # Let the terminal distinguish a standalone Escape from an Alt shortcut.
        sleep(0.2)

    def location(self, label):
        for row, line in enumerate(self.expect(label).splitlines(), 1):
            if (start := line.find(label)) >= 0:
                text = line[:start + len(label) // 2]
                column = 1 + sum(2 if east_asian_width(char) in ("W", "F") else 1 for char in text)
                return column, row
        raise AssertionError(label)

    def click(self, label):
        column, row = self.location(label)
        self.text(f"\x1b[<0;{column};{row}M\x1b[<0;{column};{row}m")

    def drag(self, column, row, offset):
        end = column + offset
        self.text(f"\x1b[<0;{column};{row}M\x1b[<32;{end};{row}M\x1b[<0;{end};{row}m")

    def close(self):
        run((*self.prefix, "kill-server"), capture_output=True, timeout=5)


def virtual_hosts(container):
    def host(*args):
        return checked("docker", "exec", container, *args)

    def inventory():
        return json.loads(host("/vis-virt-net", "--snapshot"))

    def scope(name):
        return next(item for item in inventory()["scopes"] if item["name"] == name)

    with TemporaryDirectory(prefix="vis-virt-net-hosts-") as folder:
        terminal = Terminal(Path(folder) / "terminal.sock", ["docker", "exec", "-it", container,
                                                              "/vis-virt-net", "--no-recording"])
        try:
            terminal.expect("Inventory updated")
            for name in ("pc1", "pc2"):
                terminal.keys("c")
                terminal.expect("Choose the type of resource", "Host")
                terminal.keys("Right", "Right", "Right", "Enter")
                terminal.expect("Create host")
                terminal.keys("Enter")
                terminal.expect("Host name")
                terminal.text(name)
                terminal.keys("Enter")
                terminal.expect(f"Host  {name}", "Command finished")
                assert scope(name)["host"] and scope(name)["links"][0]["admin_up"]
            host("ip", "link", "add", "name", "eth0", "netns", "pc1", "type", "veth",
                 "peer", "name", "eth0", "netns", "pc2")
            for name, address in (("pc1", "10.84.0.1/24"), ("pc2", "10.84.0.2/24")):
                host("ip", "-n", name, "address", "add", address, "dev", "eth0")
                host("ip", "-n", name, "link", "set", "eth0", "up")
            assert "1 received" in host("ip", "netns", "exec", "pc1", "ping", "-c", "1", "-W", "2", "10.84.0.2")
            assert any({edge["a_scope"], edge["b_scope"]} == {"pc1", "pc2"} for edge in inventory()["edges"])
            terminal.expect("▣ pc1", "▣ pc2", "eth0")
            terminal.keys("q")
        finally:
            terminal.close()

        restored = Terminal(Path(folder) / "restored.sock", ["docker", "exec", "-it", container,
                                                              "/vis-virt-net", "--no-recording", "--namespace", "pc1"])
        try:
            restored.expect("Host  pc1", "Virtual host", "eth0")
            restored.keys("d")
            restored.expect("Choose the type of resource", "Host")
            restored.keys(*(["Right"] * 5), "Enter")
            restored.expect("Delete host")
            restored.keys("Enter")
            restored.expect("ip netns delete pc1")
            restored.keys("Enter")
            restored.expect("Namespace  current", "Command finished")
            restored.keys("q")
        finally:
            restored.close()

    host("ip", "netns", "add", "pc1")
    assert not scope("pc1")["host"]
    for name in ("pc1", "pc2"):
        host("ip", "netns", "delete", name)
    print("PASS standalone hosts, veth connectivity, saved host type, deletion, and namespace name reuse")


def workspace(container):
    def host(*args):
        return checked("docker", "exec", container, *args)

    def ip(*args):
        return host("ip", *args)

    for name in ("current", "@current"):
        ip("netns", "add", name)
    snapshot = json.loads(host("/vis-virt-net", "--snapshot"))
    assert snapshot["scopes"][0]["name"] == "@@current" and snapshot["scopes"][0]["current"]
    for name in ("current", "@current"):
        ip("netns", "delete", name)
    print("PASS named namespace handles cannot shadow the process namespace")

    with TemporaryDirectory(prefix="vis-virt-net-live-") as folder:
        terminal = Terminal(Path(folder) / "terminal.sock", ["docker", "exec", "-it", container, "/vis-virt-net"])
        try:
            terminal.expect("ROOT", "Namespace  current", "Inventory updated")
            terminal.keys("C", "2")
            terminal.expect("Config / Theme", "#FFBE50")
            terminal.escape()
            palette = json.loads(host("cat", "/var/lib/vis-virt-net/theme.json"))
            assert palette["colors"][0] == [255, 190, 80]

            export_path = "/tmp/vis-virt-net-live.json"
            terminal.keys("F7", "F4", "Down", "Down", "C-u")
            terminal.text(export_path)
            terminal.expect("Traffic / Export", "Global inventory")
            terminal.keys("Enter")
            terminal.expect("Exported to /tmp/vis-virt-net-live.json", absent=("Traffic / Export",))
            document = json.loads(host("cat", export_path))
            assert document["inventory"]["scopes"][0]["current"]
            terminal.keys("X")
            print("PASS live theme preview, persisted preset, and Traffic inventory export")

            terminal.keys("F1")
            terminal.expect("Guides", "Layout and navigation")
            terminal.keys(*(["Down"] * 5), "Enter")
            terminal.expect("Panes › Traffic", "Record and select")
            terminal.escape()

            def action(verb, resource, operation, name):
                key, label = verb
                terminal.expect(f"[{key}] {label}")
                terminal.keys(key)
                terminal.expect(f"{label} / 1  Resource", "Choose the type of resource")
                terminal.keys(*(["Right"] * resource), "Enter")
                terminal.expect("Select the action to configure", name)
                terminal.keys(*(["Down"] * operation), "Enter")
                terminal.expect(f"{name} / 3  Options")

            def field(value):
                terminal.keys("C-u")
                if value:
                    terminal.text(value)

            def submit(preview, *result):
                terminal.expect(f"$ {preview}", "[ Run · Enter ]")
                terminal.keys("Enter")
                terminal.expect(*(result or ("Command finished",)),
                                absent=(" Actions  · ", "Updating inventory after command…", "Running: "))

            def native(command, preview, *result):
                terminal.keys(":")
                terminal.expect("Native command")
                terminal.text(command)
                terminal.expect(f"$ {preview}", "[ Run · Enter ]")
                terminal.keys("Enter")
                terminal.expect(*(result or ("Command finished",)), absent=("Native command",))
                terminal.keys("4")
                screen = terminal.expect("Command output")
                if not result:
                    # The output pane may wrap a command across rows.
                    output = " ".join(row.split("│")[-2].strip()
                                      for row in screen.splitlines() if row.count("│") >= 2)
                    assert f"$ {preview}" in output, screen
                terminal.keys("X")

            def pick(name, directions):
                terminal.escape()
                terminal.keys("n")
                terminal.expect("Network namespaces", name)
                terminal.keys(*directions, "Enter")
                terminal.expect(f"Namespace  {name}  (")

            action(("c", "Create"), 0, 0, "Create namespace")
            terminal.expect("ip netns add '<namespace-name>'", "Namespace name is required")
            terminal.keys("Enter")
            assert not ip("netns", "list")
            field("alpha")
            submit("ip netns add alpha", "Namespace  alpha  (")
            print("PASS single-press creation, live preview, required fields, and automatic selection")

            action(("c", "Create"), 0, 0, "Create namespace")
            field("alpha")
            submit("ip netns add alpha", "Command failed", "Namespace  alpha  (")
            terminal.keys("4")
            terminal.expect("Command output", "Cannot create namespace file", "exists")
            terminal.keys("X")
            native("ip netns add beta", "ip netns add beta", "Namespace  beta  (", "Command finished")
            print("PASS error output and native command navigation")

            action(("c", "Create"), 1, 0, "Create veth pair")
            field("b0")
            terminal.keys("Down", "Down")
            field("a0")
            terminal.keys("Down", "Left")
            terminal.expect("▸ alpha")
            submit("ip link add name b0 netns beta type veth peer name a0 netns alpha")

            action(("s", "Set"), 0, 0, "Set link state")
            field("b0")
            terminal.keys("Down", "Right")
            terminal.expect("$ ip -n beta link set dev b0 down")
            terminal.keys("Left")
            submit("ip -n beta link set dev b0 up", "Command finished")
            action(("a", "Add"), 0, 0, "Add address")
            field("192.0.2.2/24")
            terminal.keys("Down")
            field("b0")
            submit("ip -n beta address add 192.0.2.2/24 dev b0", "Command finished")

            ip("-n", "alpha", "link", "set", "a0", "up")
            ip("-n", "alpha", "address", "add", "192.0.2.1/24", "dev", "a0")
            ip("-n", "alpha", "address", "add", "fd00::1/64", "dev", "a0", "nodad")
            ip("-n", "beta", "address", "add", "fd00::2/64", "dev", "b0", "nodad")
            ip("-n", "beta", "link", "set", "b0", "alias", "lab endpoint")
            # A disconnected bridge and port exercise the inventory's membership edges.
            ip("-n", "beta", "link", "add", "name", "br-test", "type", "bridge")
            ip("-n", "beta", "link", "add", "name", "port-test", "type", "dummy")
            ip("-n", "beta", "link", "set", "port-test", "master", "br-test")
            ip("-n", "beta", "link", "add", "name", "inner0", "type", "veth", "peer", "name", "inner1")
            snapshot = json.loads(host("/vis-virt-net", "--snapshot"))
            edges = {(edge["kind"], edge["a_scope"], edge["a"], edge["b_scope"], edge["b"]) for edge in snapshot["edges"]}
            assert ("veth", "alpha", "a0", "beta", "b0") in edges
            assert ("bridge", "beta", "port-test", "beta", "br-test") in edges
            assert any(kind == "veth" and a_scope == b_scope == "beta" and {a, b} == {"inner0", "inner1"}
                       for kind, a_scope, a, b_scope, b in edges)
            beta = next(scope for scope in snapshot["scopes"] if scope["name"] == "beta")
            link = next(link for link in beta["links"] if link["name"] == "b0")
            assert link["alias"] == "lab endpoint" and link["admin_up"]
            assert {"192.0.2.2/24", "fd00::2/64"}.issubset(link["addresses"])
            print("PASS veth pairing, bridge membership, link state, aliases and dual-stack inventory")

            terminal.escape()
            terminal.keys("1")
            terminal.expect("Topology ▾", "─ veth", "┄ bridge", "Inspector ▾")
            terminal.click("[● b0")
            terminal.expect("Addresses", "192.0.2.2/24", "fd00::2/64")
            terminal.keys(":")
            for prefix in ("ip li", "sho", "de", "b0"):
                terminal.text(prefix)
                terminal.keys("Tab")
            terminal.expect("$ ip -n beta link show dev b0")
            terminal.escape()
            print("PASS native completion uses the selected namespace's interface")
            tcpdump_available = bool(host("sh", "-c", "command -v tcpdump || true").strip())
            if tcpdump_available:
                terminal.keys("F7")
                terminal.expect("Traffic ▾", "Recording on · 3 namespace listeners")
                terminal.expect("• beta/b0")
                sleep(0.4)
                ip("netns", "exec", "beta", "ping", "-n", "-c", "3", "-i", "0.2", "-W", "1", "192.0.2.1")
                terminal.expect("OUT ICMP", "IN ICMP")
                terminal.keys("F5", "C-u")
                for prefix in ("obs", "beta/b", "typ", "icm", "direc", "ou"):
                    terminal.text(prefix)
                    terminal.keys("Tab")
                terminal.expect("observed=beta/b0 type=ICMP direction=out")
                terminal.keys("Enter", "F4", "C-u")
                history_export = "/tmp/vis-virt-net-history.json"
                terminal.text(history_export)
                terminal.keys("Enter")
                terminal.expect(f"Exported to {history_export}")
                history = json.loads(host("cat", history_export))
                assert history["source"] == "scope_history"
                assert history["scope"] == "All" and history["selection"] == "beta/b0"
                assert len(history["packets"]) >= 3
                assert all(p["link_type"] == 276 and p["observed"] == {"namespace": "beta", "interface": "b0"}
                           and p["direction"] == "out" for p in history["packets"])
                persisted = host("cat", "/var/lib/vis-virt-net/packet-history.jsonl")
                assert any(p["observed"]["namespace"] == "beta" for p in map(json.loads, persisted.splitlines()))
                archive = "/tmp/vis-virt-net-archive.jsonl"
                terminal.keys("F4", "Down", "C-u")
                terminal.text(archive)
                terminal.keys("Enter")
                terminal.expect(f"Exported to {archive}")
                assert host("cat", archive).startswith(persisted)
                terminal.escape()
                print("PASS automatic scoped history and filtered on-disk export")
                terminal.keys("F6", "F2")
                terminal.expect("Capturing beta/b0")
                sleep(0.4)
                ip("netns", "exec", "beta", "ping", "-n", "-c", "3", "-i", "0.2", "-W", "1", "192.0.2.1")
                terminal.expect("OUT ICMP", "IN ICMP")
                terminal.keys("F2", "F5", "C-u")
                terminal.text("from=beta/b0 to=alpha/a0 type=ICMP direction=out after=2020-01-01 before=2099-01-01")
                terminal.keys("Enter", "F3")
                terminal.expect("F3 Oldest", "OUT ICMP", absent=("IN ICMP",))
                terminal.keys("Enter")
                terminal.expect("[ Summary ]", "Link type", "1 · Ethernet", "Endpoints")
                terminal.keys("Tab")
                terminal.expect("Bytes 0–", "000000")
                terminal.keys("Enter", "F4", "C-u")
                packets_path = "/tmp/vis-virt-net-packets.json"
                terminal.text(packets_path)
                terminal.keys("Enter")
                terminal.expect(f"Exported to {packets_path}")
                document = json.loads(host("cat", packets_path))
                records = document["packets"]
                assert document["sort"] == "oldest" and len(records) == 3
                assert [p["timestamp_utc"] for p in records] == sorted(p["timestamp_utc"] for p in records)
                for packet in records:
                    assert packet["direction"] == "out" and packet["metadata"]["icmp_type"] == 8
                    assert packet["sending_endpoint"] == {"namespace": "beta", "interface": "b0"}
                    assert packet["receiving_endpoint"] == {"namespace": "alpha", "interface": "a0"}
                    assert packet["metadata"]["destination_ip"] == "192.0.2.1"
                    assert len(bytes.fromhex(packet["frame_hex"])) == packet["original_length"]
                terminal.expect("Traffic ▾", "OUT ICMP")
                terminal.keys("X")
                terminal.expect("Inspector ▾", absent=("Traffic ▾",))
                terminal.keys("BTab")
                print("PASS real veth capture in both directions in Traffic, filters, sort, and exact frame JSON")
            ip("-n", "beta", "address", "add", "192.0.2.43/32", "dev", "b0")
            terminal.expect("192.0.2.43/32")
            ip("-n", "beta", "address", "delete", "192.0.2.43/32", "dev", "b0")
            terminal.expect("192.0.2.2/24", absent=("192.0.2.43/32",))
            ip("netns", "add", "canvas-external")
            terminal.expect("╭ canvas-external")
            ip("netns", "delete", "canvas-external")
            terminal.expect("╭ beta", absent=("╭ canvas-external",))
            print("PASS canvas selection and external address and namespace updates")

            terminal.keys("-")
            terminal.expect("90%", "Inspector ▾")
            zoom_row = terminal.location("[Fit]")[1]
            zoom_line = terminal.screen().splitlines()[zoom_row - 1]
            zoom_column = zoom_line.index("[+]") + 2
            terminal.text(f"\x1b[<0;{zoom_column};{zoom_row}M\x1b[<0;{zoom_column};{zoom_row}m")
            terminal.expect("100%")
            terminal.click("[Fit]")
            terminal.expect("╭ current", "╭ alpha", "╭ beta")
            original, row = terminal.location("╭ current")
            terminal.drag(original, row, 6)
            for _ in range(20):
                if terminal.location("╭ current")[0] == original + 6:
                    break
                sleep(0.08)
            else:
                raise AssertionError(terminal.screen())
            terminal.expect("Addresses", "192.0.2.2/24")
            terminal.keys("0")
            print("PASS canvas zoom, fit, and drag-to-pan with selection preserved")

            ip("netns", "add", "lab.core.wan")
            terminal.expect("(4) ▾")
            terminal.keys("0")
            terminal.expect("╭ lab ", "╭ core ", "╭ wan ")
            assert {line.split()[0] for line in ip("netns", "list").splitlines()} == {
                "alpha", "beta", "lab.core.wan"
            }
            terminal.click("╭ wan ")
            terminal.expect("Namespace  lab.core.wan")
            ip("netns", "delete", "lab.core.wan")
            terminal.expect("Namespace  current  (")
            pick("beta", ["Down", "Down"])
            terminal.keys("0")
            terminal.expect("Scope beta ▾", "No descendant namespaces", absent=("╭ alpha",))
            terminal.click("[All]")
            terminal.expect("╭ beta", absent=("•",))
            ip("netns", "exec", "beta", "ping", "-n", "-c", "3", "-i", "0.2", "-W", "1", "192.0.2.1")
            terminal.expect("•", timeout=4)
            print("PASS dotted namespace grouping and counter-driven link motion during traffic")

            terminal.keys("P", "Enter")
            terminal.expect("Network Explorer ▾", "Topology ▾", "Inspector ▾")
            terminal.keys("2")
            terminal.click("↗ IPv4  192.0.2.0/24")
            terminal.expect("beta · route", "192.0.2.0/24", "Interface    b0", "Network Explorer ▾")
            explorer_column, explorer_row = terminal.location("Network Explorer ▾")
            title_row = terminal.screen().splitlines()[explorer_row - 1]
            close_column = title_row.index("×", explorer_column - 1) + 1
            terminal.text(f"\x1b[<0;{close_column};{explorer_row}M\x1b[<0;{close_column};{explorer_row}m")
            terminal.expect("Topology ▾", "Inspector ▾", absent=("Network Explorer ▾",))
            terminal.keys("1")
            print("PASS third pane and shared route selection")

            ip("netns", "add", "beta.workload")
            ip("-n", "beta.workload", "link", "add", "nested0", "type", "dummy")
            terminal.expect("(4) ▾")
            terminal.click("Scope All ▾")
            terminal.expect("Topology scope")
            terminal.click("▾ beta")
            terminal.expect("Scope beta ▾", "╭ workload", "nested0", "[RT", absent=("╭ current", "╭ alpha", "╭ beta", "Scope stack"))
            if tcpdump_available:
                terminal.keys("F7")
                terminal.expect("Recording on · 2 namespace listeners")
                terminal.keys("/", "C-x")
                terminal.expect("Filter packets", "Protocol", "Direction")
                terminal.text("ICMP")
                terminal.keys("Down", "Down", "Down")
                terminal.text("beta.workload/l")
                terminal.keys("Tab")
                terminal.expect("beta.workload/lo")
                terminal.keys("Enter")
                ip("-n", "beta.workload", "link", "set", "lo", "up")
                ip("netns", "exec", "beta.workload", "ping", "-n", "-c", "2", "-i", "0.2", "-W", "1", "127.0.0.1")
                terminal.expect("ICMP", "beta.workload/lo (127.0.0.1)")
                terminal.keys("X")
                print("PASS automatic history includes nested namespace traffic")
            terminal.click("[○ nested0")
            terminal.expect("Namespace  beta.workload", "Scope beta ▾", "╭ workload")
            terminal.click("Scope beta ▾")
            terminal.click("All namespaces")
            terminal.expect("╭ current", "╭ alpha", "╭ beta")
            ip("netns", "delete", "beta.workload")
            terminal.expect("Namespace  current  (")
            pick("beta", ["Down", "Down"])
            print("PASS topology scope menu, nested stacks, and pinned parent while inspecting a child")

            action(("c", "Create"), 0, 1, "Create namespace group")
            terminal.text("lab.empty")
            terminal.expect("lab.empty▏", "[ Run · Enter ]")
            terminal.keys("Enter")
            terminal.expect("Created namespace group lab.empty", absent=(" Actions  · ",))
            terminal.expect("Group lab.empty", "No descendant namespaces", absent=("╭ alpha", "╭ empty "))
            host("test", "-f", "/var/lib/vis-virt-net/groups/lab.empty")
            assert "lab.empty" not in ip("netns", "list")
            terminal.click("[All]")
            action(("d", "Remove"), 0, 1, "Remove namespace group")
            terminal.text("lab.empty")
            terminal.keys("Enter")
            terminal.expect("Removed namespace group lab.empty", absent=(" Actions  · ",))
            host("test", "!", "-e", "/var/lib/vis-virt-net/groups/lab.empty")
            print("PASS inline directory-only group creation and removal")

            terminal.click("Inspector ▾")
            terminal.expect("Pane view")
            terminal.keys("Home", "Enter")
            titles = terminal.expect("Inspector ▾", "Topology ▾", absent=("Pane view",)).splitlines()[2]
            assert titles.index("Inspector ▾") < titles.index("Topology ▾")
            terminal.click("Topology ▾")
            terminal.expect("Pane view")
            terminal.keys("Down", "Enter")
            titles = terminal.expect("Topology ▾", "Inspector ▾", absent=("Pane view",)).splitlines()[2]
            assert titles.index("Topology ▾") < titles.index("Inspector ▾")
            col, row = terminal.location("Topology ▾")
            target, _ = terminal.location("Inspector ▾")
            terminal.drag(col, row, target - col)
            for _ in range(20):
                titles = terminal.screen().splitlines()[2]
                if titles.index("Inspector ▾") < titles.index("Topology ▾"):
                    break
                sleep(0.08)
            else:
                raise AssertionError(terminal.screen())
            terminal.keys("M")
            terminal.expect("Swap panes", "Move pane")
            terminal.keys("Enter")
            titles = terminal.expect("Topology ▾", "Inspector ▾", absent=("Swap panes",)).splitlines()[2]
            assert titles.index("Topology ▾") < titles.index("Inspector ▾")
            divider, row = terminal.location("↔")
            terminal.drag(divider, row, 8)
            for _ in range(20):
                if terminal.location("↔")[0] == divider + 8:
                    break
                sleep(0.08)
            else:
                raise AssertionError(terminal.screen())
            terminal.drag(divider + 8, row, -8)
            terminal.keys("P", "Enter")
            terminal.expect("Network Explorer ▾")
            terminal.keys("L", "Down", "Enter")

            def divider_columns():
                line = terminal.screen().splitlines()[row - 1]
                return [column for column, char in enumerate(line, 1) if char == "↔"]

            # Side by side puts both dividers in the same row. Wait for the
            # preset so this tests a divider at the root of the split tree.
            left, middle = 54, 107
            for _ in range(20):
                if divider_columns() == [left, middle]:
                    break
                sleep(0.08)
            else:
                raise AssertionError(terminal.screen())
            terminal.drag(middle, row, 8)
            for _ in range(20):
                if divider_columns() == [left, middle + 8]:
                    break
                sleep(0.08)
            else:
                raise AssertionError(terminal.screen())
            terminal.keys("L", "End", "Up", "Enter")
            terminal.expect("Topology ▾", "Inspector ▾", absent=("Network Explorer ▾",))
            terminal.keys("1")
            print("PASS pane view changes, swapping, and resizing the middle pane with its left edge fixed")

            terminal.keys("p", "Home", "Down", "Down", "Enter")
            terminal.expect("Network Explorer")
            terminal.keys("1")
            terminal.click("b0  ↔ alpha / a0")
            terminal.expect("b0  ↔ alpha / a0", "Addresses", "192.0.2.2/24", "fd00::2/64")
            terminal.keys("Enter")
            terminal.expect("Namespace  alpha  (", "a0  ↔ beta / b0")
            terminal.keys("Enter")
            terminal.expect("Namespace  beta  (", "b0  ↔ alpha / a0")
            print("PASS guides, Network Explorer, peer navigation and inspector addresses")

            for target in ("192.0.2.1", "fd00::1"):
                action(("i", "Inspect"), 0, 0, "Ping")
                field(target)
                terminal.keys("Down")
                field("1")
                submit(f"ip netns exec beta ping -n -c 1 -W 2 -- {target}", "Command finished")
                terminal.keys("4")
                terminal.expect("1 received")
                terminal.keys("X")

            action(("s", "Set"), 2, 0, "Replace route")
            terminal.keys("Down")
            field("198.51.100.0/24")
            terminal.keys("Down", "Down")
            field("b0")
            terminal.keys("Down")
            field("77")
            terminal.keys("Down")
            field("12")
            submit("ip -n beta -4 route replace 198.51.100.0/24 dev b0 table 77 metric 12", "Command finished")
            native("ip -4 rule add priority 12000 to 198.51.100.0/24 table 77",
                   "ip -n beta -4 rule add priority 12000 to 198.51.100.0/24 table 77")
            native("ip -4 route get 198.51.100.1", "ip -n beta -4 route get 198.51.100.1")
            terminal.keys("4")
            terminal.expect("Command output", "table 77", "dev b0")
            terminal.keys("X")
            print("PASS IPv4 and IPv6 probes, route replacement, policy rules and kernel lookup")

            action(("d", "Remove"), 0, 0, "Delete namespace")
            submit("ip netns delete beta", "Namespace  current  (")
            assert "beta" not in ip("netns", "list")
            pick("alpha", ["Down"])
            action(("d", "Remove"), 0, 0, "Delete namespace")
            ip("netns", "delete", "alpha")
            terminal.expect("Namespace  current  (", "Pending input was closed")
            assert not ip("netns", "list")
            print("PASS guided and externally triggered active-namespace deletion")

            terminal.keys(":")
            terminal.text("ip monitor link")
            terminal.expect("$ ip monitor link", "[ Run · Enter ]")
            terminal.keys("Enter")
            terminal.expect("Running: ip monitor link")
            terminal.keys("n")
            terminal.expect("Network namespaces")
            ip("netns", "add", "external")
            terminal.expect("external", "Running: ip monitor link")
            terminal.keys("C-c")
            end = monotonic() + 6
            while terminal.tmux("display-message", "-p", "-t", "test", "#{pane_dead}:#{pane_dead_status}").strip() != "1:0":
                assert monotonic() < end, terminal.screen()
                sleep(0.08)
            print("PASS live refresh during a running command and clean Ctrl-C shutdown")
        finally:
            terminal.close()

        saved = json.loads(host("cat", "/var/lib/vis-virt-net/layout.json"))
        assert set(saved["views"]) == {"explorer", "inspector"}
        restored = Terminal(Path(folder) / "restore.sock", ["docker", "exec", "-it", container, "/vis-virt-net", "--no-recording"])
        try:
            restored.expect("Network Explorer ▾", "Inspector ▾", absent=("Topology ▾",))
            restored.tmux("resize-window", "-t", "test", "-x", "34", "-y", "16")
            restored.expect("Small terminal", "Network Explorer")
            restored.keys("Tab")
            restored.expect("Inspector ▾", absent=("Network Explorer ▾",))
            restored.tmux("resize-window", "-t", "test", "-x", "160", "-y", "36")
            restored.expect("Network Explorer ▾", "Inspector ▾", absent=("Small terminal",))
            print("PASS saved layout restores after restart and survives a narrow terminal")
        finally:
            restored.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", default="vis-virt-net-test", help="Docker image with iproute2 and ping installed")
    parser.add_argument("--binary", type=Path, default=Path("target/debug/vis-virt-net"))
    parser.add_argument("--tools", type=Path, help="optional read-only directory with ip, ping and their libraries")
    args = parser.parse_args()
    options = []
    if args.tools:
        options = ["--mount", f"type=bind,source={args.tools.resolve(strict=True)},target=/test-tools,readonly",
                   "-e", "PATH=/test-tools:/usr/sbin:/usr/bin:/sbin:/bin", "-e", "LD_LIBRARY_PATH=/test-tools"]
    container = checked(
        "docker", "run", "--rm", "-d", "--network", "none",
        "--cap-add", "NET_ADMIN", "--cap-add", "SYS_ADMIN",
        "--security-opt", "apparmor=unconfined",
        "--mount", f"type=bind,source={args.binary.resolve(strict=True)},target=/vis-virt-net,readonly",
        *options, "--entrypoint", "/bin/sleep", args.image, "300",
    ).strip()
    try:
        virtual_hosts(container)
        workspace(container)
    finally:
        checked("docker", "stop", "--timeout", "2", container)


if __name__ == "__main__":
    main()
