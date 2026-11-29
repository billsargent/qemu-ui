#!/usr/bin/env bash
# Build guacd (Apache Guacamole's proxy) into a prefix. Runs on Linux, or
# inside WSL on Windows (scripts/bootstrap.sh guacd calls it there).
#
#   scripts/build-guacd.sh <prefix> [spice]
#
# Without "spice": the released guacamole-server (VNC). With "spice": the
# GUACAMOLE-261 pull request (VNC + SPICE), which is unreleased and
# experimental. Sources build in ~/.cache (the Linux filesystem, which is
# much faster than a Windows drive under WSL); only the install goes to
# <prefix>.
set -euo pipefail

PREFIX="$1"
FLAVOR="${2:-vnc}"

# Pinned sources. Bump deliberately, in a commit.
GUACD_VERSION="1.6.0"
GUACD_SHA256="8bc45675da96d7b6f39728160181e3d4ff3c08f460f6d26de5805b642bf13f2b"
SPICE_REPO="https://github.com/apache/guacamole-server.git"
SPICE_PR="688"
SPICE_COMMIT="a383501a767a8f2d45f2d798de68bf5d61f52930"

# Debian/Ubuntu packages guacd needs to build.
DEPS="build-essential autoconf automake libtool libtool-bin pkg-config git curl
  libcairo2-dev libjpeg-turbo8-dev libpng-dev uuid-dev libvncserver-dev
  libpulse-dev libssl-dev libwebp-dev libavcodec-dev libavformat-dev
  libavutil-dev libswscale-dev libglib2.0-dev libspice-client-glib-2.0-dev"

log() { printf '\033[1;34m[guacd]\033[0m %s\n' "$*"; }

missing=()
for p in cairo libpng libjpeg uuid libvncserver; do
  pkg-config --exists "$p" 2>/dev/null || missing+=("$p")
done
if [[ "$FLAVOR" == spice ]]; then
  pkg-config --exists spice-client-glib-2.0 2>/dev/null || missing+=(spice-client-glib-2.0)
fi
if ((${#missing[@]})); then
  echo "missing build dependencies: ${missing[*]}" >&2
  echo "install them with:" >&2
  echo "  sudo apt-get install -y $(echo $DEPS)" >&2
  exit 1
fi

WORK="$HOME/.cache/qemu-ui-guacd"
mkdir -p "$WORK"
cd "$WORK"

if [[ "$FLAVOR" == spice ]]; then
  [[ -d spice ]] || git clone -q "$SPICE_REPO" spice
  cd spice
  git fetch -q origin "pull/$SPICE_PR/head"
  git checkout -q "$SPICE_COMMIT"
  autoreconf -fi >/dev/null
else
  tarball="guacamole-server-$GUACD_VERSION.tar.gz"
  if [[ ! -s "$tarball" ]]; then
    log "downloading guacamole-server $GUACD_VERSION"
    curl -fL --retry 3 -o "$tarball.part" \
      "https://archive.apache.org/dist/guacamole/$GUACD_VERSION/source/$tarball"
    mv "$tarball.part" "$tarball"
  fi
  echo "$GUACD_SHA256  $tarball" | sha256sum -c --quiet
  rm -rf "guacamole-server-$GUACD_VERSION"
  tar xzf "$tarball"
  cd "guacamole-server-$GUACD_VERSION"
fi

log "building ($FLAVOR) into $PREFIX"
# Newer compilers warn where 1.6.0 builds with -Werror.
CFLAGS="-O2 -Wno-error" ./configure --prefix="$PREFIX" \
  --disable-guacenc --disable-guaclog \
  --without-rdp --without-ssh --without-telnet --disable-kubernetes >/dev/null
make -j"$(nproc)" >/dev/null
make install >/dev/null
"$PREFIX/sbin/guacd" -v
