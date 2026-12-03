# ANU-84, F78: slow and idle clients against a running server, each held for 6 s. Made-up requests, no data.
#   python3 results/anu84-hardening/slow-clients.py target/release/magpie-server <http port> <grpc port> [server flags]
# "open after 6s": the server kept the connection; "closed": the server closed it. The last line (gRPC) prints
# "data" when the server sent its HTTP/2 settings: it says nothing about closing.
import socket, subprocess, sys, time, urllib.request
binary, port, grpc = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
extra = sys.argv[4:]
p = subprocess.Popen([binary, '--dir', 'store', '--durability', 'none', '--no-ui', '--http-addr', f'127.0.0.1:{port}', '--grpc-addr', f'127.0.0.1:{grpc}', *extra], stderr=subprocess.DEVNULL)
try:
    for _ in range(300):
        try: urllib.request.urlopen(f'http://127.0.0.1:{port}/healthz', timeout=1); break
        except Exception: time.sleep(0.1)
    def held(head, wait=6):
        s = socket.create_connection(('127.0.0.1', port)); s.sendall(head); s.settimeout(wait)
        out = b''
        try:
            while True:
                b = s.recv(4096)
                if not b: return ('closed', out[:12])
                out += b
        except socket.timeout: return ('open after %ss' % wait, out[:12])
    print('slow headers:', held(b'POST /v1/count HTTP/1.1\r\nhost: x\r\ncontent-type: appl'))
    print('idle keep-alive:', held(b'GET /healthz HTTP/1.1\r\nhost: x\r\n\r\n'))
    print('slow body:', held(b'POST /v1/count HTTP/1.1\r\nhost: x\r\ncontent-type: application/json\r\ncontent-length: 100\r\n\r\n{'))
    s = socket.create_connection(('127.0.0.1', grpc)); s.settimeout(6)
    try: print('idle gRPC:', 'closed' if not s.recv(10) else 'data')
    except socket.timeout: print('idle gRPC: open after 6s')
finally:
    p.terminate(); p.wait()
