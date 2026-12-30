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
}
