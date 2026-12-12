# The new server built in a Linux container, then the 0.2.0 way of a new user on a clean Linux: the install script with a local archive, demo, doctor; and the store that 0.1.0 made on Linux.
N=~/magpie-work-notes/2026-12-12/release-bar; R=${REPO:?the folder of this repo}; cd /tmp/rel-bar
[ $(date +%H%M) -ge 1835 ] && { echo "skipped: late"; exit 3; }
mkdir -p linux/out
# first: the new crate with the oldest Rust that the docs name, in a new project (no lock file: cargo takes versions that fit the compiler)
docker run --rm --name relbar-r189 --memory 3g --cpus 4 -v $R:/src:ro -w /root rust:1.89-slim sh -c 'rustc --version; mkdir -p /crate && cp -R /src/crates /src/Cargo.toml /crate/ && cd /crate && sed -i "s/^members.*/members = [\"crates\/core\"]/" Cargo.toml && cargo new --quiet /root/app && cd /root/app && cargo add --quiet --path /crate/crates/core && awk "/^\`\`\`rust/{f=1;next}/^\`\`\`/{f=0}f" /src/crates/core/README.md > src/main.rs && cargo run --quiet --release; echo "rc $?"' > $N/rust189-new.log 2>&1; echo "$(date +%T) the new crate with Rust 1.89: $(tail -3 $N/rust189-new.log | tr '\n' ' ' | cut -c1-300)" | tee -a $N/rust-door.status
docker run -d --name relbar-lbuild --memory 5g --cpus 3 -e CARGO_BUILD_JOBS=3 -e CARGO_TARGET_DIR=/t -v $R:/src:ro -v $PWD/linux/out:/out -w /src rust:1 sh -c 'cargo build --release --locked -p magpie-server && cp /t/release/magpie-server /out/'
while [ "$(docker inspect -f '{{.State.Running}}' relbar-lbuild)" = true ]; do [ $(date +%H%M) -ge 1920 ] && docker kill relbar-lbuild; sleep 5; done
docker logs --tail 5 relbar-lbuild; rc=$(docker inspect -f '{{.State.ExitCode}}' relbar-lbuild); docker rm relbar-lbuild; echo "$(date +%T) build exit $rc"; exit $rc
