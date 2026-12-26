// Tiny S3 stub: ranged GET, PUT (If-None-Match), multipart, ListObjectsV2, POST ?delete. In memory/dir. Log of each request.
package main

import (
	"crypto/md5"
	"encoding/json"
	"encoding/xml"
	"fmt"
	"io"
	"maps"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"
)

type obj struct {
	b []byte
	t time.Time
}
type rec struct {
	T0, T1 float64
	M, K, R string
	In, Out int64
	S       int
}

var mu sync.Mutex
var objs = map[string]*obj{}
var ups = map[string]map[int][]byte{}
var upOf = map[string]string{} // key -> its last multipart upload: an older one that was given up is dropped (memory)
var recs []rec
var delay time.Duration
var bw float64 // bytes/s per connection for bodies, 0 = none
var cutMethod, cutKey string
var cutAt int64
var cutLeft int
var t00 = time.Now()
var upn int
var saved map[string]*obj

func etag(b []byte) string { return fmt.Sprintf("\"%x\"", md5.Sum(b[:min(len(b), 64)])) }

func hj(w http.ResponseWriter) {
	c, _, _ := w.(http.Hijacker).Hijack()
	if tc, ok := c.(*net.TCPConn); ok {
		tc.SetLinger(0)
	}
	c.Close()
}

func h(w http.ResponseWriter, r *http.Request) {
	if r.URL.Path == "/_ctl" {
		q := r.URL.Query()
		mu.Lock()
		defer mu.Unlock()
		if v := q.Get("delay"); v != "" {
			d, _ := strconv.Atoi(v)
			delay = time.Duration(d) * time.Millisecond
		}
		if v := q.Get("bw"); v != "" {
			bw, _ = strconv.ParseFloat(v, 64)
		}
		if v := q.Get("cutn"); v != "" {
			cutLeft, _ = strconv.Atoi(v)
			cutMethod, cutKey = q.Get("cutm"), q.Get("cutk")
			cutAt, _ = strconv.ParseInt(q.Get("cutat"), 10, 64)
		}
		if q.Get("log") != "" {
			json.NewEncoder(w).Encode(recs)
		}
		if q.Get("reset") != "" {
			recs = nil
		}
		if q.Get("save") != "" {
			saved = maps.Clone(objs)
		}
		if q.Get("restore") != "" {
			objs, recs, ups = maps.Clone(saved), nil, map[string]map[int][]byte{}
		}
		return
	}
	t0 := time.Since(t00).Seconds()
	mu.Lock()
	d, rate := delay, bw
	mu.Unlock()
	key := strings.TrimPrefix(r.URL.Path, "/")
	key = key[strings.Index(key, "/")+1:]
	q := r.URL.Query()
	rc := rec{T0: t0, M: r.Method, K: key, R: r.Header.Get("Range"), S: 200}
	if r.URL.RawQuery != "" {
		rc.K += "?" + r.URL.RawQuery
	}
	defer func() {
		rc.T1 = time.Since(t00).Seconds()
		mu.Lock()
		recs = append(recs, rc)
		mu.Unlock()
	}()
	mu.Lock()
	cut := cutLeft > 0 && r.Method == cutMethod && strings.Contains(rc.K, cutKey)
	mu.Unlock()
	take := func() bool { mu.Lock(); defer mu.Unlock(); if cutLeft > 0 { cutLeft--; return true }; return false }
	var body []byte
	if r.Method == "PUT" || r.Method == "POST" {
		if cut && r.ContentLength > cutAt && take() {
			n, _ := io.CopyN(io.Discard, r.Body, cutAt)
			rc.In, rc.S = n, -1
			hj(w)
			return
		}
		if rate > 0 {
			buf := make([]byte, 65536)
			for {
				n, e := r.Body.Read(buf)
				body = append(body, buf[:n]...)
				time.Sleep(time.Duration(float64(n) / rate * 1e9))
				if e != nil { break }
			}
		} else {
			body, _ = io.ReadAll(r.Body)
		}
		rc.In = int64(len(body))
	}
	time.Sleep(d)
	fail := func(code int, c string) {
		rc.S = code
		w.Header().Set("Content-Type", "application/xml")
		w.WriteHeader(code)
		fmt.Fprintf(w, "<Error><Code>%s</Code></Error>", c)
	}
	now := time.Now()
	switch {
	case r.Method == "GET" && q.Get("list-type") == "2":
		p := q.Get("prefix")
		after := q.Get("start-after")
		mu.Lock()
		var ks []string
		for k := range objs {
			if strings.HasPrefix(k, p) && k > after { ks = append(ks, k) }
		}
		sort.Strings(ks)
		if ct := q.Get("continuation-token"); ct != "" {
			i := sort.SearchStrings(ks, ct)
			ks = ks[i:]
		}
		var sb strings.Builder
		sb.WriteString(`<?xml version="1.0"?><ListBucketResult>`)
		if len(ks) > 1000 {
			fmt.Fprintf(&sb, "<IsTruncated>true</IsTruncated><NextContinuationToken>%s</NextContinuationToken>", ks[1000])
			ks = ks[:1000]
		} else { sb.WriteString("<IsTruncated>false</IsTruncated>") }
		for _, k := range ks {
			o := objs[k]
			sb.WriteString("<Contents><Key>"); xml.EscapeText(&sb, []byte(k))
			fmt.Fprintf(&sb, "</Key><LastModified>%s</LastModified><ETag>x</ETag><Size>%d</Size><StorageClass>STANDARD</StorageClass></Contents>", o.t.UTC().Format("2006-01-02T15:04:05.000Z"), len(o.b))
		}
		mu.Unlock()
		sb.WriteString("</ListBucketResult>")
		rc.Out = int64(sb.Len())
		w.Header().Set("Content-Type", "application/xml")
		io.WriteString(w, sb.String())
	case r.Method == "GET" || r.Method == "HEAD":
		mu.Lock(); o := objs[key]; mu.Unlock()
		if o == nil { fail(404, "NoSuchKey"); return }
		a, b := int64(0), int64(len(o.b))
		code := 200
		if rc.R != "" {
			s := strings.Split(strings.TrimPrefix(rc.R, "bytes="), "-")
			a, _ = strconv.ParseInt(s[0], 10, 64)
			if s[1] != "" { e, _ := strconv.ParseInt(s[1], 10, 64); b = min(b, e+1) }
			w.Header().Set("Content-Range", fmt.Sprintf("bytes %d-%d/%d", a, b-1, len(o.b)))
			code = 206
		}
		w.Header().Set("Content-Length", fmt.Sprint(b-a)); w.Header().Set("ETag", etag(o.b)); w.Header().Set("Last-Modified", o.t.UTC().Format(http.TimeFormat))
		w.WriteHeader(code); rc.S = code
		if r.Method == "HEAD" { return }
		data := o.b[a:b]
		if cut && int64(len(data)) > cutAt && take() {
			n, _ := w.Write(data[:cutAt]); w.(http.Flusher).Flush(); time.Sleep(200*time.Millisecond); rc.Out, rc.S = int64(n), -1
			hj(w); return
		}
		for len(data) > 0 {
			n := min(len(data), 65536)
			m, e := w.Write(data[:n]); rc.Out += int64(m)
			if e != nil { rc.S = -2; return }
			data = data[n:]
			if rate > 0 { time.Sleep(time.Duration(float64(n) / rate * 1e9)) }
		}
	case r.Method == "POST" && q.Has("uploads"):
		mu.Lock(); upn++; id := fmt.Sprint("u", upn); delete(ups, upOf[key]); upOf[key] = id; ups[id] = map[int][]byte{}; mu.Unlock()
		fmt.Fprintf(w, "<InitiateMultipartUploadResult><Bucket>b</Bucket><Key>k</Key><UploadId>%s</UploadId></InitiateMultipartUploadResult>", id)
	case r.Method == "PUT" && q.Get("uploadId") != "":
		n, _ := strconv.Atoi(q.Get("partNumber"))
		mu.Lock(); if u := ups[q.Get("uploadId")]; u != nil { u[n] = body }; mu.Unlock()
		w.Header().Set("ETag", etag(body))
	case r.Method == "POST" && q.Get("uploadId") != "":
		mu.Lock(); u := ups[q.Get("uploadId")]
		var all []byte
		for i := 1; i <= len(u); i++ { all = append(all, u[i]...) }
		objs[key] = &obj{all, now}; delete(ups, q.Get("uploadId")); mu.Unlock()
		fmt.Fprint(w, "<CompleteMultipartUploadResult><ETag>x</ETag></CompleteMultipartUploadResult>")
	case r.Method == "PUT":
		mu.Lock()
		if r.Header.Get("If-None-Match") == "*" && objs[key] != nil { mu.Unlock(); fail(412, "PreconditionFailed"); return }
		objs[key] = &obj{body, now}; mu.Unlock()
		w.Header().Set("ETag", etag(body))
	case r.Method == "POST" && q.Has("delete"):
		var dl struct{ Object []struct{ Key string } }
		xml.Unmarshal(body, &dl)
		mu.Lock()
		var sb strings.Builder
		sb.WriteString("<DeleteResult>")
		for _, o := range dl.Object { delete(objs, o.Key); fmt.Fprintf(&sb, "<Deleted><Key>%s</Key></Deleted>", o.Key) }
		mu.Unlock()
		sb.WriteString("</DeleteResult>"); io.WriteString(w, sb.String())
	case r.Method == "DELETE":
		mu.Lock(); if id := q.Get("uploadId"); id != "" { delete(ups, id) } else { delete(objs, key) }; mu.Unlock()
		w.WriteHeader(204)
	default:
		fail(501, "NotImplemented")
	}
}

func main() {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil { panic(err) }
	os.WriteFile(filepath.Join(os.Args[1]), []byte(fmt.Sprint(l.Addr().(*net.TCPAddr).Port)), 0644)
	http.Serve(l, http.HandlerFunc(h))
}
