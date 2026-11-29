# Source me: puts the project-local toolchain and QEMU first on PATH.
#   source scripts/env.sh
_QUI_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]:-$0}")/.." && pwd)"
export RUSTUP_HOME="$_QUI_ROOT/.tools/rustup"
export CARGO_HOME="$_QUI_ROOT/.tools/cargo"
export PATH="$CARGO_HOME/bin:$_QUI_ROOT/.tools/w64devkit/bin:$_QUI_ROOT/.tools/qemu:$PATH"
export QEMU_UI_QEMU_DIR="$_QUI_ROOT/.tools/qemu"
# Optional guacd builds (scripts/bootstrap.sh --guacd), as native paths.
for _d in guacd guacd-spice; do
  if [ -f "$_QUI_ROOT/.tools/$_d/sbin/guacd" ]; then
    _p="$_QUI_ROOT/.tools/$_d"
    command -v cygpath >/dev/null 2>&1 && _p="$(cygpath -w "$_p")"
    case $_d in
      guacd) export QEMU_UI_GUACD_DIR="$_p" ;;
      *) export QEMU_UI_GUACD_SPICE_DIR="$_p" ;;
    esac
  fi
done
unset _d _p
unset _QUI_ROOT
