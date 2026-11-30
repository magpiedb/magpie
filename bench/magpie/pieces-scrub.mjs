// Takes the text of the test needles out of the result files of `magpie-bench pieces` for the real data sets.
// A needle there is a word or a phrase of the data itself (real chats, real agent runs): it must not be in git.
// The needle becomes "sha256:<first 16 hex>" and keeps its kind, its group and its counts.
// usage: node bench/magpie/pieces-scrub.mjs results/pieces-real-real-*.json results/pieces-variant-real-*.json
import fs from 'node:fs'
import crypto from 'node:crypto'
let files = 0, needles = 0
for (const f of process.argv.slice(2)) {
  const d = JSON.parse(fs.readFileSync(f, 'utf8'))
  const list = d?.queries?.needles
  if (!Array.isArray(list)) continue
  let n = 0
  for (const x of list) {
    if (typeof x.needle !== 'string' || x.needle.startsWith('sha256:')) continue
    if (x.why && /^Q\d/.test(x.why) && /^zq/.test(x.needle)) continue // a made-up benchmark word (bench/real/convert.mjs plants it)
    x.needle = 'sha256:' + crypto.createHash('sha256').update(x.needle).digest('hex').slice(0, 16)
    n++
  }
  if (n) { d.needles_scrubbed = 'the needles of this real data set are written as a hash (bench/magpie/pieces-scrub.mjs)'; fs.writeFileSync(f, JSON.stringify(d, null, 2) + '\n'); files++; needles += n }
}
console.log(`${files} files, ${needles} needles written as a hash`)
