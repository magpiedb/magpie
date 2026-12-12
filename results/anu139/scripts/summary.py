"""Writes results/anu139/summary.txt from the logs of the checks (counts only; every text of the data is made up)."""
import os, re, sys
n = os.path.expanduser('~/magpie-work-notes/2026-12-12/release-bar/'); out = []
def add(t, f, pat=None):
    if not os.path.exists(n + f): out.append(f'\n## {t}\nnot run'); return
    l = [x for x in open(n + f).read().split('\n') if x.strip() and (pat is None or re.search(pat, x))]
    out.append(f'\n## {t}\n' + '\n'.join(x[:260].replace(os.path.expanduser('~'), '~') for x in l))
out.append('The result lines of the checks of 2026-12-12. New code: b49e940e, built for this check. Old: the published 0.1.0.')
out.append('"errorTextGotAnExample": a wrong request; the new error text is the old one plus an example (D403). "plainTextTakenNow": D404.')
add('The stores of 0.1.0: segments after the merges', 'a1-segments.log')
add('The server (a3_server.sh)', 'a3-server-own.log', r'^\{|exit|done')
add('The read examples of v0.1.0, over the server', 'a3-examples-server.log')
for d in ('node', 'python', 'rust'): add(f'{d} (a3_libs.sh)', f'a3-{d}.log', r'^\{|^\d\d:')
add('A bigger store (a9_big.sh)', 'a9-big.log')
for s in ('one', 'long', 'pieces', 'tenants'):
    for m in ('plain', 'pieces'): add(f'0.1.0 killed: {s}, opened by the new code, {m}', f'own-kill-{s}-{m}.log', '"stores"')
for s in ('one', 'pieces', 'tenants'): add(f'The new server killed: {s}, opened by 0.1.0', f'own-own-{s}-by010.log', '"stores"')
add('The way back (a6_back.sh)', 'own-back.log', r'^\{|^\d\d:')
add('Two servers on one store', 'a6-two-servers.log')
add('Backups (a7_backup.sh)', 'own-backup.log', r'^\{|^\d\d:')
add('S3 on MinIO (a8_s3.sh)', 'own-s3.log', r'^\{|^\d\d:')
add('The limits that the package READMEs name, on the new Node package (claims.mjs)', 'claims-new-node.log', r'^(true|FALSE|all)')
add('The quick start in clean containers', 'partB-linux-libs.log', r'^\w+(-\w+)* \(')
add('The Rust door', 'rust-door.status')
add('The builds and the repo test', 'build.status')
add('The repo test again: the first run (exit 101) stopped at a fault of the test itself, a page question with one page; the question was asked to 0.1.0 again with a smaller page', 'test-fixture-2.log', r'^test |exit')
add('Planted bugs: the repo test must fail on each, and pass with none (plant.sh)', 'build-plant.log', r'cargo test exit|skipped|planted')
add('The new server on Linux arm64, an AWS machine (linux.sh)', 'linux-aws.log', r'^\{|^==|asked|exit|glibc|^Linux|PASS|viewer|sample|demo is')
add('A not around a phrase, with and without --release (dbg.sh)', 'dbg-aws.log', r'^(==|not |target|exit)')
add('Random filters with not, release builds on the Mac (not_fuzz.mjs)', 'not-fuzz-mac.log')
open(sys.argv[1], 'w').write('\n'.join(out) + '\n')
