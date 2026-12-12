# srv.sh <binary> <log> <http port> <flags...>: starts a server, waits until it answers, prints its pid.
B=$1 L=$2 P=$3; shift 3
"$B" --http-addr 127.0.0.1:$P --grpc-addr 127.0.0.1:$((P-1)) "$@" > "$L" 2>&1 &
pid=$!
for i in $(seq 1 100); do curl -s --noproxy '*' -o /dev/null http://127.0.0.1:$P/healthz && break; kill -0 $pid 2>/dev/null || break; sleep .1; done
echo $pid
