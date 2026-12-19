# Changelog

## v0.2.3

- Document namespace-backed hosts, veth connections, IP addresses, routes, and ping in the README.
- Add versioned changelogs and publish them with releases.

## v0.2.2

- Tab cycles panes, choices, and suggestions forward. Shift+Tab cycles backward.
- Arrow keys navigate lists, fields, and packet details.
- Selection menus and completions wrap at both ends.

## v0.2.1

- Rename the package, executable, and release archives to `netvirt`.
- Launch with `sudo netvirt`. Preserve existing host definitions, settings, and packet history.

## v0.2.0

- Add standalone virtual hosts backed by Linux network namespaces, with loopback enabled automatically.
- Display hosts as devices with selectable ports and veth connections.
- Configure host IP addresses and routes, run ping, and capture traffic.
- Persist host identities across application restarts and support deleting virtual hosts.

## v0.1.1

- Simplify installation and usage documentation.

## v0.1.0

- Add automated Linux release builds for x86-64 and ARM64.
