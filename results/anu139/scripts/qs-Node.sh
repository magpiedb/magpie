mkdir -p my-node-app && cd my-node-app
npm init -y > /dev/null && npm install magpiedb > /dev/null
cat > app.mjs <<'EOF'
import { Store } from 'magpiedb'

const store = await Store.open('./traces')
await store.upsert([
  { traceId: 't1', spanId: 's1', kind: 'agent_run', startedAt: Date.now(), input: 'please refund my order' },
  { traceId: 't1', spanId: 's2', parentSpanId: 's1', kind: 'tool_call', startedAt: Date.now(), error: 'timeout' },
])
await store.commit()
const found = await store.findTraces({ anySpan: [{ text: { words: 'refund' } }], limit: 10 })
console.log(found.count, found.traces[0].traceId, found.traces[0].spanCount)
await store.close()
EOF
node app.mjs
cd ..

