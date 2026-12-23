use a0c::{MAX_JSON_BYTES, compile};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
    sync::Barrier,
    thread,
};

const EDITOR: &str = "examples/editor.a0";

#[test]
fn editor_storage_cli_round_trips_into_the_editor() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_str().unwrap();
    let bin = env!("CARGO_BIN_EXE_a0c");
    let missing = Command::new(bin)
        .args(["editor-data", EDITOR, "load", "first"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<Value>(&missing.stderr).unwrap()["code"],
        "E_CAPABILITY"
    );
    let save = |handle: &str, data: &[u8]| {
        let mut child = Command::new(bin)
            .args(["editor-data", "--root", root, EDITOR, "save", handle])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(data).unwrap();
        child.wait_with_output().unwrap()
    };
    let saved = save("first", b"[12,77]");
    assert!(saved.status.success(), "{saved:?}");
    let snapshot = dir.path().join("first.json");
    let before = fs::read(&snapshot).unwrap();
    let mut oversized = b"[1]".to_vec();
    oversized.resize(MAX_JSON_BYTES + 1, b' ');
    for (handle, data, code) in [
        ("bad_encoding", &[0xff][..], "E_UTF8"),
        ("oversized", oversized.as_slice(), "E_LIMIT"),
        ("bad_json", &b"[1,"[..], "E_JSON"),
    ] {
        let failed = save(handle, data);
        assert_eq!(failed.status.code(), Some(1), "{failed:?}");
        assert_eq!(
            serde_json::from_slice::<Value>(&failed.stderr).unwrap()["code"],
            code
        );
        assert_eq!(fs::read(&snapshot).unwrap(), before);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    let loaded = Command::new(bin)
        .args(["editor-data", "--root", root, EDITOR, "load", "first"])
        .output()
        .unwrap();
    assert!(loaded.status.success(), "{loaded:?}");
    let data: Value = serde_json::from_slice(&loaded.stdout).unwrap();
    assert_eq!(data, json!({"sum":89,"values":[12,77]}));
    let replay = Command::new(bin)
        .args([
            "run",
            EDITOR,
            "assemble",
            &data["values"].to_string(),
            "1",
            "null",
            "0",
        ])
        .output()
        .unwrap();
    assert!(replay.status.success(), "{replay:?}");
    let editor: Value = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(editor["value"]["sum"], 89);
    assert_eq!(editor["value"]["data"], json!([12, 77]));
}

#[test]
fn editor_storage_concurrent_saves_publish_only_one_complete_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let program = compile(include_str!("../examples/editor.a0")).unwrap();
    let store = program.grant_editor_storage(dir.path()).unwrap();
    let barrier = Barrier::new(4);
    let winner = thread::scope(|scope| {
        let attempts: Vec<_> = (0..4)
            .map(|value| {
                let store = &store;
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    (
                        value,
                        store.save("same", &format!("[12,{value}]"), || false),
                    )
                })
            })
            .collect();
        let mut winner = None;
        for attempt in attempts {
            let (value, result) = attempt.join().unwrap();
            match result {
                Ok(()) => assert!(winner.replace(value).is_none()),
                Err(e) => assert_eq!(e["code"], "E_STALE"),
            }
        }
        winner.unwrap()
    });
    assert_eq!(
        store.load("same").unwrap(),
        json!({"sum":12+winner,"values":[12,winner]})
    );
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn editor_storage_rejects_stale_invalid_and_cancelled_saves_without_publication() {
    let dir = tempfile::tempdir().unwrap();
    let program = compile(include_str!("../examples/editor.a0")).unwrap();
    let store = program.grant_editor_storage(dir.path()).unwrap();
    store.save("first", "[12,77]", || false).unwrap();
    let before = fs::read(dir.path().join("first.json")).unwrap();
    assert_eq!(
        store.save("first", "[-7,1]", || false).unwrap_err()["code"],
        "E_STALE"
    );
    assert_eq!(
        store.save("bad", "[1.5]", || false).unwrap_err()["code"],
        "E_TYPE"
    );
    assert_eq!(
        store
            .save("overflow", "[9223372036854775807,1,-1]", || false)
            .unwrap_err()["code"],
        "E_ARITH"
    );
    for handle in [
        "../outside",
        "sub/inside",
        "c:disk",
        "con",
        "com1",
        "a.json",
    ] {
        assert_eq!(
            store.load(handle).unwrap_err()["code"],
            "E_CAPABILITY",
            "{handle}"
        );
    }
    let fail = store.save("cancelled", "[12,77]", || {
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
        true
    });
    assert_eq!(fail.unwrap_err()["code"], "E_CANCELLED");
    assert_eq!(fs::read(dir.path().join("first.json")).unwrap(), before);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn editor_storage_rejects_non_utf8_oversize_and_non_file_values() {
    let dir = tempfile::tempdir().unwrap();
    let program = compile(include_str!("../examples/editor.a0")).unwrap();
    let store = program.grant_editor_storage(dir.path()).unwrap();
    let path = dir.path().join("candidate.json");
    fs::write(&path, [0xff]).unwrap();
    assert_eq!(store.load("candidate").unwrap_err()["code"], "E_UTF8");
    fs::write(&path, vec![b' '; MAX_JSON_BYTES + 1]).unwrap();
    assert_eq!(store.load("candidate").unwrap_err()["code"], "E_LIMIT");
    fs::create_dir(dir.path().join("directory.json")).unwrap();
    assert_eq!(store.load("directory").unwrap_err()["code"], "E_CAPABILITY");
}
