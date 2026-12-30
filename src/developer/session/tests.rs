use super::*;
use std::io::Cursor;
#[test]
fn schemas_and_transcripts() -> Result<()> {
    let v1: Vec<Value> =
        serde_json::from_str(include_str!("../../../tests/fixtures/ipc/exchange.json"))?;
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../../../tests/fixtures/ipc/consent.json"))?;
    let feedback: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/ipc/diagnostics.exchange.json"
    ))?;
    for f in v1 {
        wire::validate(&f, 1, false, 0)?;
    }
    for c in cases {
        for f in c["messages"].as_array().unwrap() {
            wire::validate(f, 2, false, 0)?;
        }
    }
    for row in feedback {
        let f = &row["frame"];
        wire::validate(f, 2, true, 0)?;
        if f["method"] == "resource.error" {
            assert!(wire::validate(f, 2, false, 0).is_err());
            assert!(wire::validate(f, 2, true, 8193).is_err());
        }
    }
    assert_eq!(
        crate::cache::digest(include_bytes!("diagnostics.schema.json")),
        SCHEMA
    );
    for (name, bytes, expected) in [
        (
            "message.schema.json",
            include_bytes!("message.schema.json").as_slice(),
            "2e353ab971233f195f3e02dedb8883902b001b2ec1d69e82932e260dfb3f538b",
        ),
        (
            "consent.schema.json",
            include_bytes!("consent.schema.json").as_slice(),
            "a80e39f5be1ce2b36933b53d531c49c9d383ee9c1f5f0df54c62594336c2ffc2",
        ),
        (
            "diagnostics.schema.json",
            include_bytes!("diagnostics.schema.json").as_slice(),
            SCHEMA,
        ),
        (
            "tests/fixtures/ipc/exchange.json",
            include_bytes!("../../../tests/fixtures/ipc/exchange.json").as_slice(),
            "53eb02f3891a818059706fe0e11403fd1c88bf524042dba0443a2f10ba1c6976",
        ),
        (
            "tests/fixtures/ipc/consent.json",
            include_bytes!("../../../tests/fixtures/ipc/consent.json").as_slice(),
            "58f8042690d93d0cc2d0e96ed7dee7ebd0fd3c92c99d7cbb3e7642e15881d260",
        ),
        (
            "tests/fixtures/ipc/diagnostics.exchange.json",
            include_bytes!("../../../tests/fixtures/ipc/diagnostics.exchange.json").as_slice(),
            "2b06da5a6d1d7cf59b087213adb6f45bbf9bd9a5d22882a70ffa047613c6439d",
        ),
    ] {
        assert!(
            !bytes.contains(&b'\r'),
            "{name} must retain canonical LF line endings"
        );
        assert_eq!(
            crate::cache::digest(bytes),
            expected,
            "{name} checksum drifted from reviewed SDK LF fixture"
        );
    }
    let attrs = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".gitattributes"),
    )?;
    assert!(
        attrs
            .lines()
            .any(|line| line.split_whitespace().eq(["*.json", "text", "eol=lf"])),
        ".gitattributes must enforce canonical LF line endings for *.json"
    );
    Ok(())
}
#[test]
fn malformed_frames() {
    for data in [b"\0\0\0\0".as_slice(), b"\x01\0\x01\0", b"\x04\0\0\0{}"] {
        assert!(wire::read(data).is_err());
    }
    for raw in [
        r#"{"a":1,"a":2}"#,
        r#"{"v":1}{}"#,
        r#"{"x":[[[[[[[[0]]]]]]]]}"#,
    ] {
        assert!(wire::decode(raw.as_bytes()).is_err());
    }
    let mut buf = vec![];
    let value = json!({"file":"ë"});
    for _ in 0..2 {
        wire::write(&mut buf, &value).unwrap();
    }
    let mut reader = Cursor::new(buf);
    for _ in 0..2 {
        assert_eq!(
            wire::decode(&wire::read(&mut reader).unwrap()).unwrap(),
            value
        );
    }
}
#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::net::UnixStream;
    fn recv(p: &mut UnixStream) -> Value {
        wire::decode(&wire::read(p).unwrap()).unwrap()
    }
    fn pair() -> (Peer, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        (
            Peer::connect(a.try_clone().unwrap(), a, 2, false).unwrap(),
            b,
        )
    }
    fn frame(session: &Value, seq: u64, method: &str, body: Value) -> Value {
        json!({"v":2,"session":session,"seq":seq,"method":method,"body":body})
    }
    fn reply(p: &mut UnixStream, name: &Value, seq: u64, method: &str, b: Value) {
        let mut bytes = vec![];
        wire::write(&mut bytes, &frame(name, seq, method, b)).unwrap();
        for chunk in bytes.chunks(3) {
            p.write_all(chunk).unwrap();
        }
    }
    fn pins() -> BTreeMap<String, String> {
        BTreeMap::from([("demo.hello".into(), "b".repeat(64))])
    }
    #[test]
    fn pending_reload_rollback_stop() -> Result<()> {
        let (mut client, mut p) = pair();
        let task = thread::spawn(move || {
            let hello = recv(&mut p);
            let s = &hello["session"];
            assert_eq!(hello["body"]["lock"], "a".repeat(64));
            reply(
                &mut p,
                s,
                1,
                "session.pending",
                json!({"deadlineMs":120000,"packages":[{"resource":"demo.hello","capabilities":["commands"]}]}),
            );
            reply(
                &mut p,
                s,
                2,
                "session.ready",
                json!({"contract":VERSION,"selected":2,"lock":"a".repeat(64)}),
            );
            let old = json!({"resource":"demo.hello","checksum":"b".repeat(64),"generation":7});
            for i in [3, 4, 6] {
                assert_eq!(recv(&mut p)["method"], "resource.inspect");
                reply(&mut p, s, i, "resource.inspected", old.clone());
                if i == 3 {
                    continue;
                }
                let request = recv(&mut p);
                assert_eq!(
                    request["body"],
                    json!({"resource":"demo.hello","generation":7,"checksum":"c".repeat(64),"lock":"d".repeat(64)})
                );
                if i == 4 {
                    reply(
                        &mut p,
                        s,
                        5,
                        "resource.failed",
                        json!({"code":"reload_failed","message":"do not echo secret"}),
                    );
                } else {
                    reply(
                        &mut p,
                        s,
                        7,
                        "resource.reloaded",
                        json!({"resource":"demo.hello","checksum":"c".repeat(64),"generation":8}),
                    );
                }
            }
            assert_eq!(recv(&mut p)["method"], "session.stop");
            reply(&mut p, s, 8, "session.stopped", json!({}));
        });
        client.start(&"a".repeat(64), pins())?;
        let fail = client
            .reload(
                "demo.hello",
                BTreeMap::from([("demo.hello".into(), "c".repeat(64))]),
                &"d".repeat(64),
            )
            .unwrap_err();
        assert!(fail.is::<Rejected>() && !fail.to_string().contains("secret"));
        client.reload(
            "demo.hello",
            BTreeMap::from([("demo.hello".into(), "c".repeat(64))]),
            &"d".repeat(64),
        )?;
        client.stop()?;
        task.join().unwrap();
        Ok(())
    }
    #[test]
    fn denial_replay_lock_and_disconnect() {
        for variant in [
            "denied",
            "gap",
            "wrong_session",
            "unknown",
            "bad_lock",
            "disconnect",
            "revoked",
        ] {
            let (mut client, mut p) = pair();
            let task = thread::spawn(move || {
                let hello = recv(&mut p);
                let mut s = hello["session"].clone();
                if variant == "disconnect" {
                    return;
                }
                if variant == "wrong_session" {
                    s = json!("0".repeat(32));
                }
                let mut f = frame(
                    &s,
                    1,
                    "session.ready",
                    json!({"contract":VERSION,"selected":2,"lock":"a".repeat(64)}),
                );
                match variant {
                    "denied" => f = frame(&s, 1, "session.denied", json!({"reason":"operator"})),
                    "revoked" => f = frame(&s, 1, "session.revoked", json!({"reason":"folder"})),
                    "gap" => f["seq"] = json!(2),
                    "unknown" => f["extra"] = json!(false),
                    "bad_lock" => f["body"]["lock"] = json!("f".repeat(64)),
                    _ => {}
                }
                wire::write(&mut p, &f).unwrap();
            });
            assert!(client.start(&"a".repeat(64), pins()).is_err());
            task.join().unwrap();
        }
    }

    #[test]
    fn prior_peer_requires_active_resource_and_matching_runtime() -> Result<()> {
        let (a, mut b) = UnixStream::pair()?;
        let mut peer = Peer::connect(a.try_clone()?, a, 1, false)?;
        let worker = thread::spawn(move || {
            let hello = recv(&mut b);
            assert_eq!(hello["body"]["versions"], json!([1]));
            let s = &hello["session"];
            let result = |id: u64, m: &str, body: Value| json!({"session":s,"v":1,"kind":"result","id":id,"method":m,"body":body});
            let event = |seq: u64, m: &str, body: Value| json!({"session":s,"v":1,"kind":"event","seq":seq,"method":m,"body":body});
            wire::write(
                &mut b,
                &result(1, "session.hello", json!({"selected":1,"runtime":"1.0.0"})),
            )
            .unwrap();
            wire::write(
                &mut b,
                &event(1, "session.ready", json!({"state":"ready","pending":0})),
            )
            .unwrap();
            wire::write(
                &mut b,
                &event(
                    2,
                    "runtime.compatibility",
                    json!({"runtime":"1.0.0","contract":"1.0.0","lua":"5.4","features":["core"]}),
                ),
            )
            .unwrap();
            assert_eq!(recv(&mut b)["method"], "logs.subscribe");
            wire::write(
                &mut b,
                &result(2, "logs.subscribe", json!({"accepted":true})),
            )
            .unwrap();
            assert_eq!(recv(&mut b)["method"], "resource.inspect");
            wire::write(&mut b,&result(3,"resource.inspect",json!({"summary":{"resource":"demo.hello","generation":1,"state":"running"},"checksum":"b".repeat(64),"dependencies":[]}))).unwrap();
            assert_eq!(recv(&mut b)["method"], "session.stop");
            wire::write(&mut b, &result(4, "session.stop", json!({"accepted":true}))).unwrap();
            wire::write(
                &mut b,
                &event(3, "session.closed", json!({"reason":"stop"})),
            )
            .unwrap();
        });
        peer.start(&"a".repeat(64), pins())?;
        peer.stop()?;
        worker.join().unwrap();
        Ok(())
    }

    #[test]
    fn ipc2_pending_outcomes_and_native_failures() {
        // Immediate session.ready (already approved folder)
        {
            let (mut client, mut p) = pair();
            let task = thread::spawn(move || {
                let hello = recv(&mut p);
                let s = &hello["session"];
                reply(
                    &mut p,
                    s,
                    1,
                    "session.ready",
                    json!({"selected":2,"contract":VERSION,"lock":"a".repeat(64)}),
                );
                assert_eq!(recv(&mut p)["method"], "resource.inspect");
                reply(
                    &mut p,
                    s,
                    2,
                    "resource.inspected",
                    json!({"resource":"demo.hello","generation":1,"checksum":"b".repeat(64)}),
                );
                assert_eq!(recv(&mut p)["method"], "session.stop");
                reply(&mut p, s, 3, "session.stopped", json!({}));
            });
            client.start(&"a".repeat(64), pins()).unwrap();
            client.stop().unwrap();
            task.join().unwrap();
        }

        // Pending -> timeout, pending -> denied(consent|disabled|operator), immediate session.failure
        for (mode, expected_substr) in [
            ("pending_timeout", "timed out after 120s"),
            ("pending_denied_consent", "declined"),
            ("pending_denied_disabled", "Developer Mode"),
            ("pending_denied_operator", "operator policy"),
            ("failure_incompatible", "incompatible"),
            ("failure_wrong_experience", "wrong_experience"),
            ("failure_integrity", "forma repair"),
            ("failure_cancelled", "cancelled"),
        ] {
            let (mut client, mut p) = pair();
            let task = thread::spawn(move || {
                let hello = recv(&mut p);
                let s = &hello["session"];
                if mode.starts_with("pending_") {
                    reply(
                        &mut p,
                        s,
                        1,
                        "session.pending",
                        json!({"deadlineMs":120000,"packages":[{"resource":"demo.hello","capabilities":["commands"]}]}),
                    );
                    match mode {
                        "pending_timeout" => {
                            reply(&mut p, s, 2, "session.timeout", json!({"afterMs":120000}))
                        }
                        "pending_denied_consent" => {
                            reply(&mut p, s, 2, "session.denied", json!({"reason":"consent"}))
                        }
                        "pending_denied_disabled" => {
                            reply(&mut p, s, 2, "session.denied", json!({"reason":"disabled"}))
                        }
                        "pending_denied_operator" => {
                            reply(&mut p, s, 2, "session.denied", json!({"reason":"operator"}))
                        }
                        _ => unreachable!(),
                    }
                } else {
                    let code = mode.strip_prefix("failure_").unwrap();
                    reply(
                        &mut p,
                        s,
                        1,
                        "session.failure",
                        json!({"code":code,"message":"private native detail"}),
                    );
                }
            });
            let err = client.start(&"a".repeat(64), pins()).unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains(expected_substr) && !msg.contains("private native detail"),
                "mode={mode} msg={msg}"
            );
            task.join().unwrap();
        }
    }

    #[test]
    fn ipc2_shop_dependency_reload_rollback_generation_and_revocation() -> Result<()> {
        let cat_old = "1".repeat(64);
        let cat_new = "2".repeat(64);
        let shop_sum = "3".repeat(64);
        let lock_old = "a".repeat(64);
        let lock_new = "b".repeat(64);
        let resources = BTreeMap::from([
            ("demo.catalog".into(), cat_old.clone()),
            ("demo.shop".into(), shop_sum.clone()),
        ]);

        let (mut client, mut p) = pair();
        let (co, cn, ss, lo, ln) = (
            cat_old.clone(),
            cat_new.clone(),
            shop_sum.clone(),
            lock_old.clone(),
            lock_new.clone(),
        );
        let task = thread::spawn(move || {
            let hello = recv(&mut p);
            let s = &hello["session"];
            reply(
                &mut p,
                s,
                1,
                "session.ready",
                json!({"selected":2,"contract":VERSION,"lock":lo}),
            );
            // Initial inspect of both resources in sorted BTreeMap order
            assert_eq!(recv(&mut p)["body"]["resource"], "demo.catalog");
            reply(
                &mut p,
                s,
                2,
                "resource.inspected",
                json!({"resource":"demo.catalog","generation":1,"checksum":co}),
            );
            assert_eq!(recv(&mut p)["body"]["resource"], "demo.shop");
            reply(
                &mut p,
                s,
                3,
                "resource.inspected",
                json!({"resource":"demo.shop","generation":1,"checksum":ss}),
            );

            // First reload attempt fails; native rolls back old version (bumping gen 1 -> 2)
            assert_eq!(recv(&mut p)["method"], "resource.inspect");
            reply(
                &mut p,
                s,
                4,
                "resource.inspected",
                json!({"resource":"demo.catalog","generation":1,"checksum":co}),
            );
            let r1 = recv(&mut p);
            assert_eq!(r1["method"], "resource.reload");
            assert_eq!(r1["body"]["generation"], 1);
            reply(
                &mut p,
                s,
                5,
                "resource.failed",
                json!({"code":"reload_failed","message":"startup error"}),
            );

            // Second reload re-inspects (sees bumped rollback gen 2 with old checksum), then succeeds at gen 3
            assert_eq!(recv(&mut p)["method"], "resource.inspect");
            reply(
                &mut p,
                s,
                6,
                "resource.inspected",
                json!({"resource":"demo.catalog","generation":2,"checksum":co}),
            );
            let r2 = recv(&mut p);
            assert_eq!(r2["method"], "resource.reload");
            assert_eq!(
                r2["body"],
                json!({"resource":"demo.catalog","generation":2,"checksum":cn,"lock":ln})
            );
            reply(
                &mut p,
                s,
                7,
                "resource.reloaded",
                json!({"resource":"demo.catalog","generation":3,"checksum":cn}),
            );

            // Reverse-dependency inspect of demo.shop sees generation bumped to 2
            let dep_insp = recv(&mut p);
            assert_eq!(dep_insp["method"], "resource.inspect");
            assert_eq!(dep_insp["body"]["resource"], "demo.shop");
            reply(
                &mut p,
                s,
                8,
                "resource.inspected",
                json!({"resource":"demo.shop","generation":2,"checksum":ss}),
            );

            // Runtime then revokes session (Developer Mode disabled) while CLI idles
            reply(
                &mut p,
                s,
                9,
                "session.revoked",
                json!({"reason":"disabled"}),
            );
        });

        client.start(&lock_old, resources)?;
        let fail = client
            .reload(
                "demo.catalog",
                BTreeMap::from([("demo.catalog".into(), cat_new.clone())]),
                &lock_new,
            )
            .unwrap_err();
        assert!(fail.is::<Rejected>());
        client.reload(
            "demo.catalog",
            BTreeMap::from([("demo.catalog".into(), cat_new.clone())]),
            &lock_new,
        )?;
        assert_eq!(client.inspect("demo.shop")?, 2);

        // Wait briefly for the revocation frame to arrive and verify idle() reports it cleanly
        let mut revoked = None;
        for _ in 0..50 {
            match client.idle() {
                Ok(()) => thread::sleep(Duration::from_millis(10)),
                Err(e) => {
                    revoked = Some(e);
                    break;
                }
            }
        }
        let msg = revoked.expect("expected revocation").to_string();
        assert!(
            msg.contains("disabled") && msg.contains("Developer Mode"),
            "{msg}"
        );
        task.join().unwrap();
        Ok(())
    }

    #[test]
    fn ipc2_base_rejects_unnegotiated_diagnostics_and_generation_regression() {
        // Base IPC 2 (extra == false) rejects unnegotiated diagnostics.v2.1 frames
        {
            let (mut client, mut p) = pair();
            let task = thread::spawn(move || {
                let hello = recv(&mut p);
                let s = &hello["session"];
                reply(
                    &mut p,
                    s,
                    1,
                    "session.ready",
                    json!({"selected":2,"contract":VERSION,"lock":"a".repeat(64)}),
                );
                assert_eq!(recv(&mut p)["method"], "resource.inspect");
                reply(
                    &mut p,
                    s,
                    2,
                    "resource.inspected",
                    json!({"resource":"demo.hello","generation":2,"checksum":"b".repeat(64)}),
                );
                // Send unnegotiated diagnostics log frame on base IPC 2 stream
                reply(
                    &mut p,
                    s,
                    3,
                    "resource.log",
                    json!({"resource":"demo.hello","generation":2,"level":"info","message":"Ready","dropped":0}),
                );
            });
            client.start(&"a".repeat(64), pins()).unwrap();
            let mut rejected = false;
            for _ in 0..50 {
                if client.idle().is_err() {
                    rejected = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(
                rejected,
                "base IPC 2 must reject unnegotiated diagnostics frames"
            );
            task.join().unwrap();
        }

        // Generation regression on reload (generation <= previous) is rejected
        {
            let (mut client, mut p) = pair();
            let task = thread::spawn(move || {
                let hello = recv(&mut p);
                let s = &hello["session"];
                reply(
                    &mut p,
                    s,
                    1,
                    "session.ready",
                    json!({"selected":2,"contract":VERSION,"lock":"a".repeat(64)}),
                );
                assert_eq!(recv(&mut p)["method"], "resource.inspect");
                reply(
                    &mut p,
                    s,
                    2,
                    "resource.inspected",
                    json!({"resource":"demo.hello","generation":5,"checksum":"b".repeat(64)}),
                );
                assert_eq!(recv(&mut p)["method"], "resource.inspect");
                reply(
                    &mut p,
                    s,
                    3,
                    "resource.inspected",
                    json!({"resource":"demo.hello","generation":5,"checksum":"b".repeat(64)}),
                );
                assert_eq!(recv(&mut p)["method"], "resource.reload");
                reply(
                    &mut p,
                    s,
                    4,
                    "resource.reloaded",
                    json!({"resource":"demo.hello","generation":5,"checksum":"c".repeat(64)}),
                );
            });
            client.start(&"a".repeat(64), pins()).unwrap();
            assert!(
                client
                    .reload(
                        "demo.hello",
                        BTreeMap::from([("demo.hello".into(), "c".repeat(64))]),
                        &"d".repeat(64),
                    )
                    .is_err()
            );
            task.join().unwrap();
        }

        // Negotiated diagnostics.v2.1 (extra == true) completes full subscription + compatibility + events
        {
            let (a, mut b) = UnixStream::pair().unwrap();
            let mut client = Peer::connect(a.try_clone().unwrap(), a, 2, true).unwrap();
            let task = thread::spawn(move || {
                let hello = recv(&mut b);
                let s = &hello["session"];
                reply(
                    &mut b,
                    s,
                    1,
                    "session.ready",
                    json!({"selected":2,"contract":VERSION,"lock":"a".repeat(64)}),
                );
                let sub = recv(&mut b);
                assert_eq!(sub["method"], "logs.subscribe");
                reply(&mut b, s, 2, "logs.subscribe", json!({"accepted":true}));
                reply(
                    &mut b,
                    s,
                    3,
                    "runtime.compatibility",
                    json!({"runtime":VERSION,"contract":VERSION,"engine":"5.8.4","role":"standalone","features":["core"],"fingerprint":FINGERPRINT}),
                );
                assert_eq!(recv(&mut b)["method"], "resource.inspect");
                reply(
                    &mut b,
                    s,
                    4,
                    "resource.inspected",
                    json!({"resource":"demo.hello","generation":1,"checksum":"b".repeat(64)}),
                );
                reply(
                    &mut b,
                    s,
                    5,
                    "resource.log",
                    json!({"resource":"demo.hello","generation":1,"level":"info","message":"Ready","dropped":0}),
                );
                assert_eq!(recv(&mut b)["method"], "session.stop");
                reply(&mut b, s, 6, "session.stopped", json!({}));
            });
            client.start(&"a".repeat(64), pins()).unwrap();
            thread::sleep(Duration::from_millis(50));
            client.idle().unwrap();
            client.stop().unwrap();
            task.join().unwrap();
        }
    }
}

#[test]
fn exit_and_private_diagnostics() {
    for (code, announced, clean) in [
        (0, true, true),
        (0, false, false),
        (23, true, false),
        (23, false, false),
    ] {
        assert_eq!(
            classify_exit(Some(code), announced)
                .unwrap_err()
                .is::<Finished>(),
            clean
        );
    }
    assert!(!classify_exit(None, true).unwrap_err().is::<Finished>());
    assert_eq!(safe_message("C:/private/key/token"), "");
    assert_eq!(
        safe_message("attempt to index a nil value (token=secret)"),
        "Attempt to index a nil value."
    );
}

#[test]
fn diagnostic_locations_require_a_local_script() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dir = temp.path();
    std::fs::create_dir(dir.join("client"))?;
    std::fs::write(dir.join("client/main.lua"), "--")?;
    assert_eq!(
        local_location("error: client/main.lua:24: secret", dir).as_deref(),
        Some("client/main.lua:24")
    );
    for raw in [
        "C:/Users/me/client/main.lua:24:",
        "client/../main.lua:2:",
        "client/secret.lua:3:",
        "client/main.lua:0:",
    ] {
        assert!(local_location(raw, dir).is_none());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn negotiated_diagnostics_allow_restored_generation_only_after_stop() -> Result<()> {
    let (a, _other) = std::os::unix::net::UnixStream::pair()?;
    let mut p = Peer::connect(a.try_clone()?, a, 2, true)?;
    p.active = true;
    p.subscribed = true;
    p.resources.insert("demo.hello".into(), (1, "d".repeat(64)));
    p.staged.insert("demo.hello".into(), "f".repeat(64));
    let rows: Vec<Value> = serde_json::from_str(include_str!(
        "../../../tests/fixtures/ipc/diagnostics.exchange.json"
    ))?;
    for method in ["runtime.compatibility", "resource.error"] {
        let frame = &rows
            .iter()
            .find(|r| r["frame"]["method"] == method)
            .unwrap()["frame"];
        p.event(frame)?;
    }
    let restored = json!({"method":"resource.started","body":{"resource":"demo.hello","generation":3,"checksum":"d".repeat(64)}});
    assert!(p.event(&restored).is_err());
    p.event(&json!({"method":"resource.stopped","body":{"resource":"demo.hello","generation":1,"state":"stopped"}}))?;
    p.event(&restored)?;
    assert_eq!(p.resources["demo.hello"].0, 3);
    Ok(())
}
