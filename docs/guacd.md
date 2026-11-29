# guacd display engines

qemu-ui can show a VM's screen through [Apache Guacamole](https://guacamole.apache.org/)'s
proxy, guacd, as well as through noVNC. Two engines use it:

| Engine | What it carries | Status |
|---|---|---|
| `vnc:guacd` | The VM's VNC display | Uses the released guacamole-server 1.6.0 |
| `spice:guacd` | The VM's SPICE display | **Experimental**: needs an unreleased build of the SPICE work (GUACAMOLE-261, guacamole-server pull request #688) |

Both are optional. When guacd isn't installed, the engines are listed as
unavailable with the reason, and noVNC and the native SPICE handoff work as
before.

## How it works

- The daemon starts guacd itself, listening on `127.0.0.1` only, the first
  time a viewer attaches. It stops it when the daemon exits.
- The browser opens `/ws/guac/{vnc|spice}/{vm}` with the same single-use
  ticket (sent as the WebSocket subprotocol, never in the URL) and `Origin`
  check as the noVNC console.
- The daemon performs the Guacamole handshake with guacd. The host, port and
  VNC/SPICE password guacd connects with never come from or go to the browser.
- Browser instructions are parsed. Mouse, keyboard, clipboard, resize and
  file streams are forwarded only while that viewer holds control; watch-only
  viewers and viewers without control keep receiving the screen. The viewer
  limit, idle timeout and "take control" work as they do for noVNC.
- **guacd is a generic proxy.** Like any guacd, its loopback port accepts
  connections from every local user of the machine, and it will connect
  wherever a client tells it to. qemu-ui therefore never relies on guacd for
  access control: every target it hands guacd needs a password. QEMU's VNC
  on loopback TCP (Windows) and its SPICE server use per-run passwords. On
  Linux, where QEMU's VNC is a passwordless unix socket, the daemon puts a
  one-shot loopback VNC endpoint in front of it that demands VNC
  authentication with a fresh one-time password, known only to that guacd
  session, before it opens the socket. Treat a multi-user host as you would
  for any loopback service.

## Choosing an engine

- **Per VM:** *Preferred console* in the VM's display settings
  (`display.engine` in the spec: `vnc:novnc`, `vnc:guacd` or `spice:guacd`).
  The daemon lists that engine first.
- **Per viewer:** the console's engine menu. The choice is remembered in that
  browser only.

## Installing guacd

```sh
scripts/bootstrap.sh guacd
source scripts/env.sh
```

This builds both flavours from pinned sources with `scripts/build-guacd.sh`,
into `.tools/guacd` (VNC) and `.tools/guacd-spice` (VNC and SPICE). The build
needs a C toolchain and the libraries listed at the top of that script; on
Debian or Ubuntu it prints the `apt-get install` line when something is
missing.

### Linux

guacd builds and runs natively. A distribution's `guacd` on `PATH` is also
used for `vnc:guacd` when no project build exists.

### Windows (WSL)

guacd has no Windows build, so on Windows the daemon runs the Linux build
inside WSL through `wsl.exe`. The bootstrap step builds it inside your
default WSL distribution and installs it onto the Windows drive.

WSL must use **mirrored networking** (`networkingMode=mirrored` in
`%UserProfile%\.wslconfig`, then `wsl --shutdown`). With it, guacd's loopback
listener is reachable from Windows and guacd reaches QEMU's loopback VNC and
SPICE ports, so nothing listens beyond loopback. In WSL's default NAT mode
QEMU's display would have to listen on a non-loopback address for guacd to
reach it; qemu-ui refuses that and shows the engine as unavailable with the
reason instead.

## Limits

- Audio, USB redirection and multiple monitors aren't offered through guacd
  yet.
- `spice:guacd` follows an open pull request and may change or break when
  that work lands upstream; the native SPICE handoff (`spice:native`) is the
  supported way to use SPICE.
- The guacamole-common-js client is vendored from the official 1.6.0 source
  release (`web/src/vendor/`).
