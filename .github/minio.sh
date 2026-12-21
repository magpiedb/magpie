#!/bin/sh
# A MinIO for the S3 tests of `magpie-server` (crates/s3/AGENTS.md, "MinIO and tests"), on Linux x86_64.
# dl.min.io no longer serves binaries (the project is archived), so this takes the binary out of the Homebrew bottle
# of RELEASE.2025-10-15T17-29-55Z, checked by its SHA-256. The bottle's binary names Homebrew's loader
# (`@@HOMEBREW_PREFIX@@/lib/ld.so`), which a runner does not have: a wrapper starts it with the system loader.
#
#   .github/minio.sh <folder>    writes <folder>/minio-bin and the wrapper <folder>/minio-wrapper, checks that the
#                                wrapper runs, and prints the wrapper's path (for MINIO_BIN).
set -eu
dir="${1:?usage: .github/minio.sh <folder>}"
mkdir -p "$dir"
dir="$(cd "$dir" && pwd)"
SHA=a36e522f309bb9a9c4487133ccab4c1b8c62b1f31f5afb177f090ea3e3eb78e5
LOADER=/lib64/ld-linux-x86-64.so.2
# ghcr.io serves a public blob to an anonymous token; `QQ==` is the one Homebrew itself sends.
curl -fsSL --retry 3 -H 'Authorization: Bearer QQ==' -o "$dir/minio.tar.gz" "https://ghcr.io/v2/homebrew/core/minio/blobs/sha256:$SHA" >&2
echo "$SHA  $dir/minio.tar.gz" | sha256sum -c - >&2
tar -xzf "$dir/minio.tar.gz" -O minio/2025-10-15T17-29-55Z/bin/minio >"$dir/minio-bin"
chmod +x "$dir/minio-bin"
printf '#!/bin/sh\nexec "%s" "%s" "$@"\n' "$LOADER" "$dir/minio-bin" >"$dir/minio-wrapper"
chmod +x "$dir/minio-wrapper"
version="$("$dir/minio-wrapper" --version | head -1)"
case "$version" in
  *RELEASE.2025-10-15T17-29-55Z*) echo "minio: $version" >&2 ;;
  *) echo "minio: FAILED: the wrapper says '$version', not RELEASE.2025-10-15T17-29-55Z" >&2; exit 1 ;;
esac
echo "$dir/minio-wrapper"
