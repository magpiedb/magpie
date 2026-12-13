// One line of lib-live.jsonl: node live-line.mjs <store> <label> <set> <durability> <rc>
import fs from 'node:fs'
const [store, label, set, durability, rc] = process.argv.slice(2)
const i = JSON.parse(fs.readFileSync(`${store}.ingest.json`, 'utf8')), t = fs.readFileSync(`${store}.time`, 'utf8')
const n = (re) => Number(t.match(re)?.[1] ?? NaN)
const numbers = Object.fromEntries(Object.entries(i).filter(([, v]) => typeof v === 'number'))
console.log(JSON.stringify({ label, set, durability, rc: +rc, cpu_s: +(n(/User time \(seconds\): ([\d.]+)/) + n(/System time \(seconds\): ([\d.]+)/)).toFixed(1), ...numbers }))
