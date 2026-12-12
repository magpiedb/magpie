# The quick start, "Download", word by word, in a home folder with nothing in it. $1: macos-arm64 or linux-arm64
set -x
date +%s.%N > /dev/null
t0=$(date +%s)
mkdir -p ~/magpie-try && cd ~/magpie-try
V=0.1.0 P=$1
curl -fLO "https://github.com/magpiedb/magpie/releases/download/v$V/magpie-server-$V-$P.tar.gz"
curl -fLO "https://github.com/magpiedb/magpie/releases/download/v$V/SHA256SUMS"
if command -v shasum >/dev/null; then grep " magpie-server-$V-$P.tar.gz\$" SHA256SUMS | shasum -a 256 -c; else grep " magpie-server-$V-$P.tar.gz\$" SHA256SUMS | sha256sum -c; fi
tar -xzf "magpie-server-$V-$P.tar.gz"
export PATH="$PWD/magpie-server-$V-$P:$PATH"
magpie-server --dir ./traces &
sleep 1
echo "T server up after $(($(date +%s)-t0)) s"
