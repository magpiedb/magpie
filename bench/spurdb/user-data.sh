#!/bin/bash
# First boot of a machine of bench/spurdb (aws.sh fills @BUCKET@ and @M@). Runs as root, once, by cloud-init. No secret
# is in here: the machine reads and writes the bucket of the run with its instance role (IMDSv2).
shutdown -h +480   # dead-man switch: the instance-initiated shutdown behavior is `terminate`, so this ends it after 8 h
exec > /var/log/magpie-setup.log 2>&1
set -euo pipefail
trap 'echo "setup exit=$?" > /var/log/magpie-setup.exit' EXIT
B=@BUCKET@ M=@M@
date -u
dev=$(lsblk -dpno NAME,MODEL | awk '/Instance Storage/ {print $1; exit}')
mkfs.xfs -q -f "$dev"; mkdir -p /mnt/nvme; mount -o noatime "$dev" /mnt/nvme
W=/mnt/nvme; mkdir -p $W/{tmp,out,in,bin,home,pool,store,queue,queue-done}; chmod 1777 $W/tmp
dnf install -y -q gcc gcc-c++ make cmake perl perl-Digest-SHA jq tar xz gzip git time xfsprogs perf strace sysstat java-17-amazon-corretto-headless
export RUSTUP_HOME=$W/rustup CARGO_HOME=$W/cargo UV_INSTALL_DIR=/usr/local/bin HOME=/root
(cd $W/tmp; curl -fsSLO https://nodejs.org/dist/v24.11.0/SHASUMS256.txt; curl -fsSLO https://nodejs.org/dist/v24.11.0/node-v24.11.0-linux-arm64.tar.xz
 grep " node-v24.11.0-linux-arm64.tar.xz\$" SHASUMS256.txt | sha256sum -c -; tar -xJf node-v24.11.0-linux-arm64.tar.xz -C /usr/local --strip-components=1)
curl -LsSf https://astral.sh/uv/0.11.29/install.sh | sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain 1.99.1 --no-modify-path
export PATH=$W/cargo/bin:/usr/local/bin:$PATH
aws s3 cp --only-show-errors --recursive "s3://$B/in/" $W/in/
mkdir $W/magpie && tar -C $W/magpie -xzf $W/in/repo.tgz && tar -C $W/magpie -xzf $W/in/spurdb.tgz
mkdir -p /usr/share/dict && cp $W/in/words /usr/share/dict/words
cat > $W/env.sh << EOF
export W=$W OUT=$W/out BUCKET=$B M=$M MACHINE="$M: \$(cat $W/out/machine.txt 2> /dev/null)" HOME=/root RUSTUP_HOME=$RUSTUP_HOME CARGO_HOME=$CARGO_HOME
export PATH=$W/venv/bin:$PATH AWS_DEFAULT_REGION=us-east-1 AWS_REGION=us-east-1
BENCH="taskset -c 8-15 python $W/magpie/bench/spurdb/bench.py"
EOF
T=$(curl -s -X PUT http://169.254.169.254/latest/api/token -H 'X-aws-ec2-metadata-token-ttl-seconds: 60')
echo "$(curl -s -H "X-aws-ec2-metadata-token: $T" http://169.254.169.254/latest/meta-data/instance-type) $(nproc) CPUs $(awk '/MemTotal/ {printf "%.0f GiB", $2/1048576}' /proc/meminfo) kernel $(uname -r)" > $W/out/machine.txt
install -m 755 $W/magpie/bench/ec2/pack-out.sh /usr/local/bin/magpie-pack-out
systemd-run --quiet --collect --unit=bench-queue -p KillMode=process bash $W/magpie/bench/spurdb/queue.sh
date -u

# ---- the programs ----
uv venv -q --python 3.12 $W/venv
uv pip install -q --python $W/venv/bin/python -r $W/magpie/bench/spurdb/requirements.txt
build() {
  cd $W/magpie
  # the product: the release build of the commit, nothing changed
  cargo build --release -p magpie-server && cp target/release/magpie-server $W/bin/magpie-server
  # the same commit for a profile only: frame pointers and line tables
  CARGO_TARGET_DIR=$W/target-perf CARGO_PROFILE_RELEASE_DEBUG=line-tables-only RUSTFLAGS="-C force-frame-pointers=yes" cargo build --release -p magpie-server && cp $W/target-perf/release/magpie-server $W/bin/magpie-server-perf
  # for the "N indexing threads" rows only: one changed line
  mkdir $W/magpie-threads && tar -C $W/magpie-threads -xzf $W/in/repo.tgz && cd $W/magpie-threads && git apply $W/magpie/bench/spurdb/magpie-threads.patch
  CARGO_TARGET_DIR=$W/target-threads cargo build --release -p magpie-server && cp $W/target-threads/release/magpie-server $W/bin/magpie-server-threads
}
data() {
  cd $W/magpie
  (cd bench/real && npm ci --silent)
  mkdir -p data/raw/swe-smith
  S=https://huggingface.co/datasets/SWE-bench/SWE-smith-trajectories/resolve/08e109b4a59eaeebf80e4675cd125d42e7ac99a4/data
  for f in tool-00001-of-00008 tool-00002-of-00008; do curl -fsSL --retry 5 -o data/raw/swe-smith/$f.parquet $S/$f.parquet; done
  echo "2d3a4fcdb89bf4ec4485a1abc41d92645a446d115705cbe882dd5fe148afec3a  data/raw/swe-smith/tool-00001-of-00008.parquet
13a95587cfc2fac8e2d6130b25167c02362add1cf969888574328a49dc8ad319  data/raw/swe-smith/tool-00002-of-00008.parquet" | sha256sum -c -
  node bench/real/convert.mjs swe-smith data/raw/swe-smith/tool-0000{1,2}-of-00008.parquet
  node bench/gen.mjs heavy
  (cd data && sha256sum -c $W/in/data.sha256)   # the same bytes as on the laptop
}
(cd $W/magpie/bench/spurdb/loadgen && CARGO_TARGET_DIR=$W/target-loadgen cargo build --release && cp $W/target-loadgen/release/spurload $W/bin/) > $W/out/build-loadgen.log 2>&1
build > $W/out/build-magpie.log 2>&1 & b=$!
data > $W/out/data.log 2>&1 & d=$!
wait $d
R=$W/magpie/data/real-swe-smith
(p() { $W/bin/spurload "$@"; }
 p prep --data $R --out $W/pool/swe; p truth --data $R --out $W/pool/swe.truth.json
 p prep --data $W/magpie/data/heavy --out $W/pool/heavy; p truth --data $W/magpie/data/heavy --out $W/pool/heavy.truth.json
 p prep --data $R --out $W/pool/long --rounds 12 --days 7; p truth --data $R --out $W/pool/long.truth.json --rounds 12 --days 7) > $W/out/pools.log 2>&1
wait $b
{ echo "commit=$(cat $W/in/MAGPIE_SHA)"; $W/bin/magpie-server --version; uv pip list --python $W/venv/bin/python | grep -i spurdb; rustc --version; sha256sum $W/bin/*; ls -l $W/pool; } > $W/out/versions.txt 2>&1
date -u
touch $W/setup.done
