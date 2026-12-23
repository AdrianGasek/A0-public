use a0c::{MAX_SOURCE_BYTES, MAX_VIEW_MANIFEST_BYTES, compile};
use serde_json::{Value, json};
use std::{env, fs, process::Command};

const MEMORY: &str = include_str!("../examples/views/memory.json");
const EDITOR: &str = include_str!("../examples/views/editor.json");
const CONVERTER: &str = include_str!("../examples/views/converter.json");

#[test]
fn view_checker_accepts_the_three_application_manifests() {
    for (source, manifest, controls, list_rows) in [
        ("examples/memory.a0", "examples/views/memory.json", 7, 0),
        ("examples/editor.a0", "examples/views/editor.json", 4, 12),
        (
            "examples/converter.a0",
            "examples/views/converter.json",
            4,
            0,
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_a0c"))
            .args(["view-check", source, manifest])
            .output()
            .unwrap();
        assert!(output.status.success(), "{manifest}: {output:?}");
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            result,
            json!({"ok":true,"schema":1,"controls":controls,"visible_list_rows":list_rows})
        );
    }
}

#[test]
fn view_checker_enforces_the_manifest_limit_at_the_cli_boundary() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("view.json");
    for (size, accepted) in [
        (MAX_VIEW_MANIFEST_BYTES, true),
        (MAX_VIEW_MANIFEST_BYTES + 1, false),
        (MAX_SOURCE_BYTES + 1, false),
    ] {
        let mut bytes = CONVERTER.as_bytes().to_vec();
        bytes.resize(size, b' ');
        fs::write(&path, bytes).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_a0c"))
            .args(["view-check", "examples/converter.a0"])
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(if accepted { 0 } else { 1 }));
        if !accepted {
            let error: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(error["code"], "E_VIEW", "{size} bytes");
            assert_eq!(error["bytes_limit"], MAX_VIEW_MANIFEST_BYTES);
        }
    }
}

#[test]
fn view_checker_rejects_duplicate_members_before_validating_bindings() {
    let program = compile(include_str!("../examples/converter.a0")).unwrap();
    for (member, manifest) in [
        (
            "on",
            CONVERTER.replace(
                r#""on": "use_celsius""#,
                r#""o\u006e": "no_handler", "on": "use_celsius""#,
            ),
        ),
        (
            "schema",
            CONVERTER.replacen(r#""schema": 1"#, r#""schema": 0, "schema": 1"#, 1),
        ),
    ] {
        let error = program.check_view(&manifest).unwrap_err();
        assert_eq!(error["code"], "E_VIEW");
        assert!(
            error["detail"]
                .as_str()
                .unwrap()
                .contains(&format!("duplicate manifest member {member}")),
            "{error}"
        );
    }
}

#[test]
fn view_checker_rejects_bad_ids_payloads_and_bindings() {
    let program = compile(include_str!("../examples/editor.a0")).unwrap();
    let original: Value = serde_json::from_str(EDITOR).unwrap();
    for (row, column, field, value, detail) in [
        (2_usize, 1_usize, "id", json!("numbers"), "control ID"),
        (2, 0, "payload", json!("text"), "event payload"),
        (2, 0, "on", json!("update.missing"), "unknown action"),
        (1, 0, "items", json!("selected"), "integer buffer"),
        (1, 0, "rows", json!(129), "visible row limit"),
        (2, 1, "enabled", json!("sum"), "display binding"),
        (2, 1, "rust", json!("return result;"), "unsupported field"),
    ] {
        let mut manifest = original.clone();
        manifest["rows"][row][column][field] = value;
        let error = program.check_view(&manifest.to_string()).unwrap_err();
        assert_eq!(error["code"], "E_VIEW");
        assert!(
            error["detail"].as_str().unwrap().contains(detail),
            "{error}"
        );
    }
}

#[test]
fn view_checker_limits_total_rows_and_duplicate_shortcuts() {
    let editor = compile(include_str!("../examples/editor.a0")).unwrap();
    let mut manifest: Value = serde_json::from_str(EDITOR).unwrap();
    let mut list = manifest["rows"][1][0].clone();
    list["rows"] = json!(128);
    list["id"] = json!("extra_one");
    let mut other = list.clone();
    other["id"] = json!("extra_two");
    manifest["rows"][1] = json!([manifest["rows"][1][0].clone(), list, other]);
    let error = editor.check_view(&manifest.to_string()).unwrap_err();
    assert_eq!(error["code"], "E_VIEW");
    assert_eq!(error["detail"], "total visible list row limit exceeded");

    let memory = compile(include_str!("../examples/memory.a0")).unwrap();
    let mut manifest: Value = serde_json::from_str(MEMORY).unwrap();
    manifest["rows"][2][1]["shortcut"] = json!("r");
    let error = memory.check_view(&manifest.to_string()).unwrap_err();
    assert_eq!(error["code"], "E_VIEW");
    assert_eq!(error["detail"], "invalid or duplicate shortcut r");
}

#[test]
fn view_checker_rejects_move_of_state_buffer_and_effectful_projection() {
    let source = "record state data:buf
record display size:i64
fn init -> state
  data = buf
  next = make state data:data
  ret next
end
fn view data:&buf -> display
  size = len data
  next = make display size:size
  ret next
end";
    let manifest = json!({"schema":1,"init":"init","view":"view","inputs":["data"],"rows":[
        [{"id":"size","kind":"label","label":"Size","value":"size"}]
    ]})
    .to_string();
    assert!(compile(source).unwrap().check_view(&manifest).is_ok());
    let owned = source.replace("data:&buf", "data:buf");
    let error = compile(&owned).unwrap().check_view(&manifest).unwrap_err();
    assert_eq!(error["detail"], "invalid read-only view input data");
    let effect = source.replace(
        "size = len data",
        "read = read_file \"status\"\n  size = bytes read",
    );
    let error = compile(&effect).unwrap().check_view(&manifest).unwrap_err();
    assert_eq!(error["detail"], "view requires a host capability");
}

#[test]
fn view_checker_rejects_an_event_with_transitive_capability_requirement() {
    let source = include_str!("../examples/converter.a0").replace(
        "fn use_celsius current:state -> state\n  value = read current value",
        "fn use_celsius current:state -> state\n  value = call load",
    ) + "\nfn load -> i64\n  contents = read_file \"status\"\n  size = bytes contents\n  ret size\nend\n";
    let program = compile(&source).unwrap();
    let error = program.check_view(CONVERTER).unwrap_err();
    assert_eq!(error["code"], "E_VIEW");
    assert_eq!(error["detail"], "use_celsius requires a host capability");
}

#[test]
fn planned_edit_rejects_an_invalid_manifest_projection_before_commit() {
    let program = compile(include_str!("../examples/editor.a0")).unwrap();
    let mut manifest: Value = serde_json::from_str(EDITOR).unwrap();
    manifest["rows"].as_array_mut().unwrap().push(json!([
        {"id":"sign","kind":"meter","label":"Sign","used":"sum","left":"selected"}
    ]));
    run_native_view_probe(
        &program,
        &manifest.to_string(),
        r#"fn main() {
    let mut state = (logic::INIT)().unwrap();
    let allocation = state.f_data.as_ptr();
    let mut display = logic::project(&state).unwrap();
    let mut magnitude = None;
    let result = logic::event(&mut state, &mut display, &mut magnitude, sum::replacement, "value", Payload::Number(-77));
    assert_eq!(result, Err("E_RANGE"));
    assert_eq!(state.f_data, [12, 34]);
    assert_eq!((display.f_sum, state.f_sum, magnitude), (46, 46, None));
    assert_eq!(state.f_undo_index, None);

    logic::event(&mut state, &mut display, &mut magnitude, sum::replacement, "value", Payload::Number(77)).unwrap();
    let before = magnitude;
    let result = logic::event(&mut state, &mut display, &mut magnitude, sum::replacement, "value", Payload::Number(-77));
    assert_eq!(result, Err("E_RANGE"));
    assert_eq!(state.f_data, [12, 77]);
    assert_eq!((display.f_sum, state.f_sum, magnitude), (89, 89, before));
    assert_eq!((state.f_undo_index, state.f_undo_value), (Some(1), 34));
    logic::event(&mut state, &mut display, &mut magnitude, sum::replacement, "undo", Payload::Unit).unwrap();
    assert_eq!(state.f_data, [12, 34]);
    assert_eq!(state.f_data.as_ptr(), allocation);
}
"#,
    );
}

#[test]
fn converter_uses_the_shared_adapter_and_preserves_its_last_valid_result() {
    let program = compile(include_str!("../examples/converter.a0")).unwrap();
    run_native_view_probe(
        &program,
        CONVERTER,
        r#"fn main() {
    let mut state = (logic::INIT)().unwrap();
    let mut shown = logic::project(&state).unwrap();
    let mut cache = None;
    assert_eq!(shown.f_answer, "32.00 °F");
    let mut apply = |id, payload| {
        let result = logic::event(&mut state, &mut shown, &mut cache, sum::replacement, id, payload);
        (result, shown.f_answer.clone())
    };
    assert_eq!(apply("temperature", Payload::Text("-40".into())), (Ok(()), "-40.00 °F".into()));
    for input in ["invalid", "-40.000", " -40", "92233720368547758.08"] {
        assert_eq!(
            apply("temperature", Payload::Text(input.into())),
            (Err("E_ARITH"), "-40.00 °F".into()),
            "{input:?}"
        );
    }
    assert_eq!(apply("fahrenheit", Payload::Unit), (Ok(()), "-40.00 °C".into()));
    assert_eq!(apply("temperature", Payload::Text("212".into())), (Ok(()), "100.00 °C".into()));
    assert_eq!(apply("temperature", Payload::Text("31.99".into())), (Ok(()), "-0.01 °C".into()));
    assert_eq!(logic::a0_to_celsius(i64::MIN), Ok(-5124095576030432782));
    assert_eq!(logic::a0_to_fahrenheit(-5124095576030432782), Ok(i64::MIN));
    assert_eq!(logic::a0_to_fahrenheit(i64::MAX), Err("E_ARITH"));
}
"#,
    );
}

fn run_native_view_probe(program: &a0c::Program, manifest: &str, main: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    fs::write(
        path.join("logic.rs"),
        program.desktop_rust(manifest).unwrap(),
    )
    .unwrap();
    fs::write(
        path.join("bindings.rs"),
        include_str!("../desktop/src/bindings.rs"),
    )
    .unwrap();
    fs::write(path.join("sum.rs"), include_str!("../desktop/src/sum.rs")).unwrap();
    let harness =
        "#![forbid(unsafe_code)]\nmod bindings;\nmod logic;\nmod sum;\npub use bindings::*;\n";
    fs::write(path.join("probe.rs"), [harness, main].concat()).unwrap();
    let exe = path.join(format!("probe{}", env::consts::EXE_SUFFIX));
    let build = Command::new("rustc")
        .args(["--edition=2024", "-O"])
        .arg(path.join("probe.rs"))
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let result = Command::new(exe).output().unwrap();
    assert!(result.status.success(), "{result:?}");
}

#[test]
fn view_checker_rejects_unknown_application_fields() {
    let program = compile(include_str!("../examples/converter.a0")).unwrap();
    let mut manifest: Value = serde_json::from_str(CONVERTER).unwrap();
    manifest["application"] = json!("converter");
    let error = program.check_view(&manifest.to_string()).unwrap_err();
    assert_eq!(error["detail"], "unsupported field application");
}
