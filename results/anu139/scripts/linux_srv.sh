set -e
apt-get update -qq >/dev/null; apt-get install -y -qq curl ca-certificates >/dev/null 2>&1
t0=$(date +%s)
sed -e 's/P=macos-arm64/P=linux-arm64/' -e 's/shasum -a 256 -c .*/sha256sum -c/' /s/dl.sh > /tmp/dl.sh
. /tmp/dl.sh 2>/tmp/curl.err
magpie-server --dir ./traces > server.log 2>&1 &
sleep 1; echo "T download and start: $(($(date +%s)-t0)) s"; cat server.log
bash /s/term2.sh /q/quickstart.mdx 2>&1 | cut -c1-330
