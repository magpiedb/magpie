#!/bin/zsh
# The Rust part of the quick start, word by word, on clean machines: containers with Rust 1.89, 1.88 and the newest, and this Mac with an empty cargo home.
L=~/magpie-work-notes/2026-12-12/release-bar; cd /tmp/rel-bar
late() { [ $(date +%H%M) -ge 1915 ]; }
for t in 1.89-slim 1-slim 1.88-slim; do
  late && { echo "$t skipped: late" >> $L/rust-door.status; continue; }
  docker pull -q rust:$t > /dev/null 2>&1
  s=$(date +%s); docker run --rm --name relbar-rust-$t --memory 3g --cpus 4 -v $PWD/scripts/qs-Rust.sh:/qs.sh:ro -w /root rust:$t sh -c 'rustc --version; sh /qs.sh; echo "rc $?"; grep -A1 "name = \"ordered-float\"" my-rust-app/Cargo.lock' > $L/rust-door-$t.log 2>&1
  echo "$(date +%T) rust:$t exit $? $(( $(date +%s) - s )) s: $(grep -v '^ ' $L/rust-door-$t.log | tail -5 | tr '\n' ' ' | cut -c1-300)" >> $L/rust-door.status
done
late || { H=/tmp/rel-bar/home-rust; rm -rf $H; mkdir $H; s=$(date +%s)
(cd $H && env -i HOME=$H RUSTUP_HOME=$HOME/.rustup CARGO_HOME=$H/.cargo CARGO_BUILD_JOBS=4 SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk PATH=$HOME/.cargo/bin:/usr/bin:/bin nice sh /tmp/rel-bar/scripts/qs-Rust.sh) > $L/rust-door-mac.log 2>&1
echo "$(date +%T) mac exit $? $(( $(date +%s) - s )) s: $(tail -2 $L/rust-door-mac.log | tr '\n' ' ' | cut -c1-300)" >> $L/rust-door.status; rm -rf $H; }
