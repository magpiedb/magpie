#!/bin/sh
# Installs magpie-server from GitHub Releases (ANU-95):
#
#   curl -fsSL https://raw.githubusercontent.com/magpiedb/magpie/main/scripts/install.sh | sh
#
# It downloads the archive of your system and SHA256SUMS of the release, checks the checksum, and puts the program
# in ~/.local/bin (it changes no shell file; it prints the PATH line if that folder is not on your PATH).
#   MAGPIE_VERSION=0.1.0       a release (default: the newest)
#   MAGPIE_INSTALL_DIR=<dir>   where the program goes (default: ~/.local/bin)
# Systems: macOS (Apple silicon, Intel), Linux with glibc (x64, arm64). Others: Docker or a build from source
# (https://docs.magpiedb.com/quickstart). The test: crates/server/tests/install.rs.
# The whole script is one function, called on its last line: a download cut in the middle runs nothing.
set -eu

main() {

  repo=https://github.com/magpiedb/magpie
  base=${MAGPIE_DOWNLOAD_URL:-$repo/releases/download} # the tests point it at a folder of their own
  dest=${MAGPIE_INSTALL_DIR:-${HOME:?HOME is not set: give MAGPIE_INSTALL_DIR}/.local/bin}

  say() { printf 'magpie install: %s\n' "$*" >&2; }
  die() {
    say "$*"
    exit 1
  }
  need() { command -v "$1" > /dev/null 2>&1 || die "this script needs '$1'"; }
  need curl
  need tar
  need uname

  os=$(uname -s)
  arch=$(uname -m)
  case $os in
    Darwin) os=macos ;;
    Linux)
      os=linux
      # The Linux build needs glibc 2.17 or newer. Its version: getconf (part of glibc; on musl it does not know
      # GNU_LIBC_VERSION), else the first line of `ldd --version` (glibc: "ldd (GNU libc) 2.39"; musl: "musl libc").
      # A slim glibc image can have neither: then the script cannot tell, says so and goes on. (A file
      # /lib/ld-musl-* alone is no proof: a glibc system can have musl installed too.)
      libc=$(getconf GNU_LIBC_VERSION 2> /dev/null) || libc=
      v=
      case $libc in
        'glibc '[0-9]*) v=${libc#glibc } ;;
        *)
          l=$(ldd --version 2>&1) || true
          case $l in
            *musl*) die "this Linux has no glibc (Alpine or another musl system?): the release needs glibc 2.17 or newer. Use Docker (ghcr.io/magpiedb/magpie-server) or build from source: https://docs.magpiedb.com/quickstart" ;;
            *GLIBC* | *'GNU libc'* | *'GNU C Library'*) v=$(printf '%s\n' "$l" | awk 'NR == 1 { print $NF }') ;;
            *)
              for f in /lib/ld-musl-*; do
                [ -e "$f" ] && die "this Linux has no glibc (Alpine or another musl system?): the release needs glibc 2.17 or newer. Use Docker (ghcr.io/magpiedb/magpie-server) or build from source: https://docs.magpiedb.com/quickstart"
              done
              say "cannot tell the C library of this Linux (no getconf, no ldd): the release needs glibc 2.17 or newer"
              ;;
          esac
          ;;
      esac
      if [ -n "$v" ]; then
        major=${v%%.*}
        minor=${v#*.}
        minor=${minor%%[!0-9]*}
        case $major in '' | *[!0-9]*) die "cannot read the glibc version '$v': give a Linux with glibc 2.17 or newer, or use Docker" ;; esac
        if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "${minor:-0}" -lt 17 ]; }; then
          die "glibc $v is older than 2.17: the release cannot run on this Linux. Use Docker (ghcr.io/magpiedb/magpie-server) or build from source: https://docs.magpiedb.com/quickstart"
        fi
      fi
      ;;
    *) die "no release for $os: use Docker (ghcr.io/magpiedb/magpie-server) or build from source: https://docs.magpiedb.com/quickstart" ;;
  esac
  case $arch in
    arm64 | aarch64) arch=arm64 ;;
    x86_64 | amd64) arch=x64 ;;
    *) die "no release for $os on $arch: build from source: https://docs.magpiedb.com/quickstart" ;;
  esac

  version=${MAGPIE_VERSION:-}
  if [ -z "$version" ]; then
    # The newest release: GitHub sends /releases/latest on to /releases/tag/v<version> (no API call, no rate limit).
    url=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$repo/releases/latest") || die "cannot reach $repo"
    version=${url##*/tag/v}
    case $version in
      '' | */*) die "cannot read the newest release from $url: give MAGPIE_VERSION" ;;
    esac
  fi
  version=${version#v}
  name=magpie-server-$version-$os-$arch

  tmp=$(mktemp -d "${TMPDIR:-/tmp}/magpie-install.XXXXXX")
  trap 'rm -rf "$tmp"' EXIT INT TERM HUP

  say "downloading $name.tar.gz"
  curl -fsSL -o "$tmp/$name.tar.gz" "$base/v$version/$name.tar.gz" || die "cannot download $base/v$version/$name.tar.gz"
  curl -fsSL -o "$tmp/SHA256SUMS" "$base/v$version/SHA256SUMS" || die "cannot download $base/v$version/SHA256SUMS"

  want=$(awk -v f="$name.tar.gz" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
  [ -n "$want" ] || die "SHA256SUMS has no line for $name.tar.gz"
  if command -v shasum > /dev/null 2>&1; then
    got=$(shasum -a 256 "$tmp/$name.tar.gz" | awk '{ print $1 }')
  elif command -v sha256sum > /dev/null 2>&1; then
    got=$(sha256sum "$tmp/$name.tar.gz" | awk '{ print $1 }')
  else
    die "this script needs 'shasum' or 'sha256sum' to check the download"
  fi
  [ "$got" = "$want" ] || die "the checksum of $name.tar.gz is wrong (want $want, got $got): nothing was installed"
  say "checksum OK"

  tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
  [ -f "$tmp/$name/magpie-server" ] || die "the archive has no $name/magpie-server"
  mkdir -p "$dest"
  # A new file and a rename: a server that runs from the old file keeps running.
  cp "$tmp/$name/magpie-server" "$dest/.magpie-server.new"
  chmod 755 "$dest/.magpie-server.new"
  mv -f "$dest/.magpie-server.new" "$dest/magpie-server"
  say "installed $("$dest/magpie-server" --version) in $dest"

  # Is the install folder on the PATH, and is its magpie-server the one the shell runs? Folders are compared by
  # their real paths: a `/` at the end, a symbolic link or a relative name is the same folder.
  real() { (cd "$1" 2> /dev/null && pwd -P); }
  here=$(real "$dest")
  # The folder as the user wrote it, made absolute (the lines below are for the user; macOS's /tmp is a link).
  case $dest in
    /*) shown=${dest%/} ;;
    *) shown=$(pwd)/${dest%/} ;;
  esac
  on_path=no
  set -f
  old_ifs=$IFS
  IFS=:
  for d in ${PATH:-}; do
    if [ -n "$d" ] && [ "$(real "$d")" = "$here" ]; then
      on_path=yes
      break
    fi
  done
  IFS=$old_ifs
  set +f
  if [ $on_path = yes ]; then
    cmd=magpie-server
  else
    cmd=$shown/magpie-server
    say "$shown is not on your PATH. Add it (in ~/.zshrc or ~/.bashrc to keep it):"
    printf '\n  export PATH="%s:$PATH"\n\n' "$shown" >&2
  fi
  # Another magpie-server before this one on the PATH (an older install): the shell runs that one.
  first=$(command -v magpie-server 2> /dev/null) || first=
  case $first in
    */*) first_dir=$(real "${first%/*}") ;;
    *) first_dir= ;;
  esac
  if [ -n "$first" ] && [ "$first_dir" != "$here" ]; then
    say "$first comes first on your PATH ($("$first" --version 2> /dev/null || echo 'its version is not known')): \`magpie-server\` runs that one. Remove it, or put $shown before it on your PATH."
    cmd=$shown/magpie-server
  fi
  if "$dest/magpie-server" demo --help > /dev/null 2>&1; then
    say "next: $cmd demo     (sample agent runs, then open the viewer address it prints)"
    say "your own traces: $cmd     (then point your app at http://127.0.0.1:4318)"
  else
    # Release 0.1.0 has no demo and no default store folder.
    say "next: $cmd --dir ~/magpie-traces     (then open http://127.0.0.1:4318/)"
  fi
}

main "$@"
