# netvirt

A Linux terminal workspace for viewing and managing network namespaces, interfaces, routes, and packet captures.

## Install

Download the archive for your architecture from [Releases](https://github.com/Akshat-Sabharwal/netvirt/releases), extract it, and run:

```sh
tar -xzf "netvirt-linux-$(uname -m).tar.gz"
sudo install -m 0755 netvirt /usr/local/bin/netvirt
sudo netvirt
```

Requires Linux and `iproute2`. Install `ping` for connectivity checks and `tcpdump` for packet capture. The application requires root privileges. Use `--demo` for the demo, `--snapshot` for an inventory snapshot, or `--namespace NAME` to select a namespace.

## Controls

- `F1`: guides and workflows; `?`: keyboard shortcuts
- `n`: select namespace; `g`: select scope
- `Tab` / `Shift+Tab`: cycle panes, choices, or completions forward or backward; arrows navigate
- `c`, `a`, `s`, `w`, `d`, `i`: create, add, set, connect, remove, inspect
- `:`: run a supported native networking command
- `F7`: traffic; `F6`: capture; `F4`: export
- `r`: refresh; `q`: quit

## Virtual hosts

Use `c` → **Host** → **Create host** to create a standalone network device backed by a named Linux network namespace. Its loopback is enabled automatically. Create a veth pair to connect a host port to another host, a namespace, or a bridge port. Select the host or one of its ports to configure IP addresses, routes, and ping tests using the existing actions. Host types are preserved across application restarts.

## Build and test

Install a stable Rust toolchain, then run:

```sh
cargo build --release --locked
cargo test --locked
```

Packet history and workspace settings are stored in `/var/lib/netvirt`. Existing installations can continue using their data directory at `/var/lib/vis-virt-net`. Packet captures may contain sensitive data.
