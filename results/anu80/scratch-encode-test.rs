
    /// SCRATCH (ANU-80, not committed): the time of `Wal::encode` itself. ENC=<set>,<spans>,<batch>
    #[test]
    #[ignore]
    fn scratch_time_of_encode() {
        use std::io::BufRead;
        let arg = std::env::var("ENC").unwrap_or_else(|_| "heavy,4000,1000".into());
        let a: Vec<&str> = arg.split(',').collect();
        let (n, batch): (usize, usize) = (a[1].parse().unwrap(), a[2].parse().unwrap());
        let file = std::io::BufReader::new(File::open(format!("/Users/anuragojha/.t3/worktrees/magpie/t3-b4a2b3d5/data/{}/spans.ndjson", a[0])).unwrap());
        let spans: Vec<Span> = file
            .lines()
            .take(n)
            .map(|l| {
                let v: serde_json::Value = serde_json::from_str(&l.unwrap()).unwrap();
                let t = |k: &str| v[k].as_str().map(String::from);
                let mut s = Span::new(t("traceId").unwrap(), t("spanId").unwrap(), t("spanType").unwrap(), v["startedAt"].as_i64().unwrap());
                (s.parent_span_id, s.name, s.model, s.user_id) = (t("parentSpanId"), t("name").unwrap(), t("model"), t("userId"));
                (s.input, s.output, s.error) = (t("input").unwrap(), t("output").unwrap(), t("error"));
                (s.ended_at, s.input_tokens, s.output_tokens) = (v["endedAt"].as_i64(), v["inputTokens"].as_u64().unwrap(), v["outputTokens"].as_u64().unwrap());
                s
            })
            .collect();
        for refs in [false, true, false, true] {
            let mut times = Vec::new();
            let mut bytes = 0;
            for _ in 0..11 {
                let t = std::time::Instant::now();
                bytes = spans.chunks(batch).map(|b| Wal::encode(&OpRef::Spans { replace: false, spans: b }, refs).unwrap().bytes.len()).sum::<usize>();
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!("ENC {arg} refs={refs}: {bytes} bytes; best {:.2} ms, median {:.2} ms", times[0], times[5]);
        }
    }
}
