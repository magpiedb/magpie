#!/bin/bash
# Test of pack-out.sh on Linux, with a fake `aws` and a fake `hostname` (no AWS call). On the laptop, in a container,
# as a user that is not root (a read-only folder must stop root's `sed` too):
#   docker run --rm --user 65534:65534 -v "$PWD/bench/ec2:/t:ro" debian:stable-slim bash /t/test-pack-out.sh
# Exit 0 when every check passes.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
ACCT=123456789012 HOST=ip-10-1-2-3.ec2.internal SHORT=ip-10-1-2-3 IPS="10.1.2.3 172.31.0.9"
mkdir -p "$T/bin" "$T/up" "$T/work"
cat > "$T/bin/aws" <<EOF
#!/bin/bash
# fake aws: the account id, or a copy of the upload into $T/up
[ -f "$T/sts-fails" ] && [ "\$1" = sts ] && exit 254
case "\$1 \$2" in
  "sts get-caller-identity") echo $ACCT ;;
  "s3 cp") src=\$4; dst=\${5#s3://}; mkdir -p "$T/up/\$(dirname "\$dst")"; cp "\$src" "$T/up/\$dst" ;;
  *) echo "fake aws: \$*" >&2; exit 2 ;;
esac
EOF
cat > "$T/bin/hostname" <<EOF
#!/bin/bash
case "\${1:-}" in -s) echo $SHORT ;; -I) echo "$IPS " ;; *) echo $HOST ;; esac
EOF
chmod +x "$T/bin/aws" "$T/bin/hostname"
export PATH="$T/bin:$PATH" MAGPIE_PACK_WORK="$T/work"
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }

# 1. A missing out folder: nothing to pack, no upload, exit 0.
MAGPIE_OUT="$T/none" bash "$HERE/pack-out.sh" bkt run1 > "$T/o1" 2>&1; rc=$?
check "no out folder: exit 0" '[ $rc -eq 0 ]'
check "no out folder: says so" 'grep -q "nothing to pack" "$T/o1"'
check "no out folder: no upload" '[ -z "$(ls -A "$T/up")" ]'

# 2. Files with the account id, the host names and the addresses: all replaced, the files all there.
mkdir -p "$T/out/sub"
printf '{"arn":"arn:aws:iam::%s:role/x","host":"%s","short":"%s","ip":"10.1.2.3","ip2":"172.31.0.9"}\n' $ACCT $HOST $SHORT > "$T/out/a.json"
printf 'line one\nrole of %s on %s\n' $ACCT $SHORT > "$T/out/sub/b.log"
printf 'bin\000%s\000data' $ACCT > "$T/out/c.data"
printf 'count 10712283\n' > "$T/out/d.txt"   # matches 10.1.2.3 if its dots were any character
MAGPIE_OUT="$T/out" bash "$HERE/pack-out.sh" bkt run1 > "$T/o2" 2>&1; rc=$?
check "pack: exit 0" '[ $rc -eq 0 ]'
check "pack: says packed" 'grep -q "^packed .* (all)" "$T/o2"'
up="$T/up/bkt/deploy/run1/out/out.tar.gz"
check "pack: uploaded to deploy/<run>/out/out.tar.gz" '[ -s "$up" ]'
mkdir -p "$T/x" && tar -xzf "$up" -C "$T/x"
check "pack: every file is in it" '[ -f "$T/x/a.json" ] && [ -f "$T/x/sub/b.log" ] && [ -f "$T/x/c.data" ]'
check "pack: no account id" '! grep -rqa "$ACCT" "$T/x"'
check "pack: no host name" '! grep -rqa -e "$HOST" -e "$SHORT" "$T/x"'
check "pack: no address" '! grep -rqa -e "10\.1\.2\.3" -e "172\.31\.0\.9" "$T/x"'
check "pack: placeholders" 'grep -q "<account>" "$T/x/a.json" && grep -q "<host>" "$T/x/a.json" && grep -q "<ip>" "$T/x/a.json"'
check "pack: the out folder itself is not changed" 'grep -q "$ACCT" "$T/out/a.json"'
check "pack: no work files left" '[ -z "$(ls "$T/work" | grep -v pack-out.lock)" ]'
check "pack: a dot of an address is a dot" 'grep -qx "count 10712283" "$T/x/d.txt"'

# 2b. light (the machine's own packs): the *.data files are left out, the rest is the same.
rm -rf "$T/up"/* "$T/x"
MAGPIE_OUT="$T/out" bash "$HERE/pack-out.sh" bkt run1 light > "$T/o2b" 2>&1; rc=$?
mkdir -p "$T/x" && tar -xzf "$up" -C "$T/x"
check "light: exit 0" '[ $rc -eq 0 ] && grep -q "(light)" "$T/o2b"'
check "light: no .data file" '[ ! -e "$T/x/c.data" ]'
check "light: the other files" '[ -f "$T/x/a.json" ] && [ -f "$T/x/sub/b.log" ] && [ -f "$T/x/d.txt" ]'
check "light: no account id, host or address" '! grep -rqa -e "$ACCT" -e "$SHORT" -e "10\.1\.2\.3" "$T/x"'

# 3. The account id cannot be read: nothing is sent.
rm -rf "$T/up"/*; touch "$T/sts-fails"
MAGPIE_OUT="$T/out" bash "$HERE/pack-out.sh" bkt run1 > "$T/o3" 2>&1; rc=$?
rm -f "$T/sts-fails"
check "no account id: exit 1" '[ $rc -eq 1 ]'
check "no account id: no upload" '[ -z "$(ls -A "$T/up")" ]'

# 4. A replace that fails (a folder that cannot be written): nothing is sent, nothing is left.
rm -rf "$T/up"/*
mkdir -p "$T/out/ro" && printf 'on %s\n' $HOST > "$T/out/ro/e.log" && chmod 555 "$T/out/ro"
MAGPIE_OUT="$T/out" bash "$HERE/pack-out.sh" bkt run1 > "$T/o4" 2>&1; rc=$?
chmod 755 "$T/out/ro"
check "replace fails: exit 1" '[ $rc -eq 1 ]'
check "replace fails: says nothing sent" 'grep -q "nothing sent" "$T/o4"'
check "replace fails: no upload" '[ -z "$(ls -A "$T/up")" ]'
check "replace fails: no work files left" '[ -z "$(ls "$T/work" | grep -v pack-out.lock)" ]'

echo "failures: $fails"
[ $fails -eq 0 ]
