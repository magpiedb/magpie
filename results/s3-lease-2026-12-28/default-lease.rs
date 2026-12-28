// Not a test of the repo. To run it: put it in the place of `a_long_upload_keeps_the_lease` in
// crates/server/tests/s3/upgrade.rs. LEASE_CASE is `upload`, `late` or `never`.
pub fn a_long_upload_keeps_the_lease(env: &Env) -> Res<Value> {
    // A writer with the default flags: lease 60 s, one upload each 10 s.
    let case = std::env::var("LEASE_CASE").unwrap_or_default();
    let (p, proxy) = ("default-lease", env.proxy()?);
    let w = Srv::writer_at(env, Some(&proxy.endpoint()), "default-w", p, &env.dir("default-w"), &[])?;
    let mut writes = Writes::new(67, 200);
    let mut ops = fill(&w, &mut writes, 5)?;
    w.uploaded(records(&ops))?;
    let b = env.bucket(p)?;
    // The age of the newest manifest, as a second server sees it.
    let age = || -> Res<f64> { let (_, at) = b.newest().map_err(|e| e.to_string())?.ok_or("no manifest")?; Ok((std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64 - at) as f64 / 1000.0) };
    let second = |n: usize| Srv::writer(env, &format!("default-w2-{n}"), p, &env.dir(&format!("default-w2-{n}")), &[]);
    let until = |secs: f64| -> Res<()> { while age()? < secs { pause(20); } Ok(()) };
    let mut seen = Vec::new();
    match case.as_str() {
        // An upload that begins just before the renewal is due and takes long, and one renewal in it that is 1.9 s late.
        "upload" => {
            proxy.add(Rule::on("PUT", "/seg/", Fault::Delay(Duration::from_secs(120))));
            until(28.8)?;
            ops.extend(fill(&w, &mut writes, 1)?);
            proxy.add(Rule::on("PUT", "/manifest/", Fault::Delay(Duration::from_millis(1900))).times(1));
            let t = Instant::now();
            pause(31_300); // the newest manifest at the begin is now about 60.1 s old
            let a = age()?;
            let e = second(0).err();
            seen.push(json!({"secondsAfterTheWrite": t.elapsed().as_secs_f64(), "ageOfTheNewestManifest": a, "aSecondServerTookTheStore": e.is_none()}));
            ensure!(e.is_some(), "another writer took the store in the middle of an upload: {seen:?}");
        }
        // No renewal gets through for this many seconds after it was due, then all do.
        "late" => {
            let cut = proxy.add(Rule::on("PUT", "/manifest/", Fault::Cut));
            until(55.0)?;
            proxy.remove(cut);
            pause(9_000);
            let a = age()?;
            let e = second(0).err();
            seen.push(json!({"renewalLateBySeconds": 25, "ageOfTheNewestManifestAt64s": a, "aSecondServerTookTheStore": e.is_none()}));
            ensure!(e.is_some(), "the store went to another writer: {seen:?}");
        }
        // No renewal gets through at all: how old is the newest manifest when a second server may take the store?
        _ => {
            proxy.add(Rule::on("PUT", "/manifest/", Fault::Cut));
            until(50.0)?;
            for n in 0.. {
                let a = age()?;
                let took = second(n).is_ok();
                seen.push(json!({"ageOfTheNewestManifest": a, "aSecondServerTookTheStore": took}));
                if took { break; }
                pause(500);
            }
        }
    }
    Ok(json!({"case": case, "seen": seen}))
}
