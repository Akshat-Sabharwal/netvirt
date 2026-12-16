# vis-virt-net

A Linux terminal workspace for viewing and managing network namespaces, interfaces, routes, and packet captures.

## Install

Download the archive for your architecture from [Releases](https://github.com/Akshat-Sabharwal/netvirt/releases), extract it, and run:

```sh
tar -xzf vis-virt-net-linux-<architecture>.tar.gz
sudo ./vis-virt-net
```

Requires Linux and `iproute2`. Install `ping` for connectivity checks and `tcpdump` for packet capture. The application requires root privileges. Use `--demo` for the demo, `--snapshot` for an inventory snapshot, or `--namespace NAME` to select a namespace.

## Controls

- `F1`: guides and workflows; `?`: keyboard shortcuts
- `n`: select namespace; `g`: select scope
- `c`, `a`, `s`, `w`, `d`, `i`: create, add, set, connect, remove, inspect
- `:`: run a supported native networking command
- `F7`: traffic; `F6`: capture; `F4`: export
- `r`: refresh; `q`: quit

## Build and test

Install a stable Rust toolchain, then run:

```sh
cargo build --release --locked
cargo test --locked
```

Packet history and workspace settings are stored in `/var/lib/vis-virt-net`. Packet captures may contain sensitive data.
