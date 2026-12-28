# ssh-jumper

English · [한국어](README.ko.md)

ssh-jumper is a macOS menu bar app for reaching private services over SSH. Forward a single local port or send TCP traffic for selected IPv4 ranges through an SSH host. Each profile can use its own jump hosts, excluded ranges, and DNS settings.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/en-onboarding.png" alt="First-run guide: pick an SSH host, then a whole private range or one service"></td>
    <td width="50%"><img src="docs/screenshots/en-status.png" alt="Status screen while connected, with tunnel latency"></td>
  </tr>
  <tr>
    <td align="center">First-run guide</td>
    <td align="center">Status</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/screenshots/en-settings.png" alt="Route map showing each profile's hosts and what it reaches"></td>
    <td width="50%"><img src="docs/screenshots/en-traffic.png" alt="Traffic per range and per IP"></td>
  </tr>
  <tr>
    <td align="center">Route map</td>
    <td align="center">Traffic</td>
  </tr>
</table>

The screenshots use example hosts and sample traffic.

## Install

Install with Homebrew:

```sh
brew install --cask x-mesh/tap/ssh-jumper
```

Upgrade with `brew upgrade --cask x-mesh/tap/ssh-jumper`. The app is ad-hoc signed and not notarized, so the cask removes the quarantine attribute after installation.

## Run from source

On macOS, install Xcode Command Line Tools, Rust with Cargo (2024 edition support), and Node.js with npm. From the repository root, run

```sh
make dev
```

This installs the npm dependencies and starts the Tauri app. To build and install the release app in `/Applications`, run `make install`, then `make run`.

## Forward your first port

Suppose your SSH host can reach a PostgreSQL server at `db.internal:5432`.

1. Check that `ssh -o BatchMode=yes bastion` connects without prompting. Replace `bastion` with your SSH alias. If your key needs a passphrase, load it into your SSH agent first.
2. Open **Profiles → New profile**, name the profile, and select the alias from `~/.ssh/config`. The app fills in the user, port, identity file, and jump hosts.
3. Choose **Add forward**. Set the listen port to `15432`, destination host to `db.internal`, and destination port to `5432`. Click **Save**.
4. In **Status**, select the profile and click **Connect**. Point your database client at `127.0.0.1:15432`.

## Reach a private network

Add and enable a range such as `10.20.0.0/16` to reach multiple services at their private addresses. Exclude any subnets that should stay on your direct connection.

For internal names, specify a DNS server and the domains it should resolve. The returned IP address must fall within an enabled, non-excluded range for the connection to use the tunnel.

When you connect a profile with ranges or DNS, the app installs a network helper in `/Library/PrivilegedHelperTools`. The app registers the helper as a LaunchDaemon. macOS asks for an administrator password only to install, update, or remove the helper. Usual connections do not ask for it.

If a dialog asks to replace the helper and you did not update or reinstall the app, cancel it.

To remove only the helper, open **Settings**. Under **Network helper**, click **Remove**.

To remove the app and the helper, use the method that matches your installation:

- If you installed the app with Homebrew, run `brew uninstall --cask x-mesh/tap/ssh-jumper`.
- If you installed the app from source, run `make uninstall`.

If you only move the app to the Trash, the helper stays on your Mac.

If the helper is installed, `brew upgrade` removes it and asks for your password in the terminal. The app installs the helper again on your next connection with ranges or DNS.

## Development

| Command | Purpose |
| --- | --- |
| `make build` | Build `target/release/bundle/macos/ssh-jumper.app` with the helper |
| `make package` | Build the app and zip it as `target/package/ssh-jumper-macos-<version>-<arch>.zip` |
| `make test` | Run Rust workspace tests |
| `make check` | Run tests, Clippy, the frontend build, and UI checks (requires the `jstyle` CLI) |

## Release

Run `make bump VERSION=0.2.0` to set the version in `package.json`, `src-tauri/tauri.conf.json`, every `Cargo.toml`, and both lock files. `make version` checks that they agree. Pushing a tag such as `v0.2.0` runs `.github/workflows/release.yml`. The workflow builds arm64 and x86_64 zips, publishes a GitHub release, and writes `Casks/ssh-jumper.rb` to [x-mesh/homebrew-tap](https://github.com/x-mesh/homebrew-tap). The tap update needs the `HOMEBREW_TAP_GITHUB_TOKEN` secret.
