mkdir -p my-python-app && cd my-python-app
python3 -m venv .venv && .venv/bin/pip install -q magpiedb   # Homebrew's Python and many Linux systems refuse pip outside a venv
cat > app.py <<'EOF'
import time
from magpiedb import Store

now = int(time.time() * 1000)  # times are Unix milliseconds
with Store.open("./traces") as store:
    store.upsert([
        {"traceId": "t1", "spanId": "s1", "kind": "agent_run", "startedAt": now, "input": "please refund my order"},
        {"traceId": "t1", "spanId": "s2", "parentSpanId": "s1", "kind": "tool_call", "startedAt": now, "error": "timeout"},
    ])
    store.commit()
    found = store.find_traces({"anySpan": [{"text": {"words": "refund"}}], "limit": 10})
    print(found["count"], found["traces"][0]["traceId"], found["traces"][0]["spanCount"])
EOF
.venv/bin/python app.py
cd ..

