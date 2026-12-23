use a0c::{compile, patch};
use serde_json::{Value, json};
use std::{env, fs, process::Command};

fn rejected(src: &str, code: &str) -> Value {
    let diag = compile(src).err().expect("invalid program accepted");
    assert_eq!(diag["code"], code, "{diag}");
    diag
}

fn cli(args: &[&str], success: bool) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_a0c"))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(if success { 0 } else { 1 }),
        "{args:?} {out:?}"
    );
    serde_json::from_slice(if success { &out.stdout } else { &out.stderr }).unwrap()
}

#[test]
fn batch_reuses_code_and_reads_each_argument_row() {
    let rows = cli(
        &[
            "batch",
            "examples/ratio.a0",
            "safe_ratio",
            "[84,2]",
            "[84,0]",
            "[-9223372036854775808,1]",
        ],
        true,
    );
    let calls = rows["calls"].as_array().unwrap();
    assert_eq!(calls.len(), 3);
    for (i, expected) in [42, 0, i64::MIN].iter().enumerate() {
        assert_eq!(calls[i]["value"], *expected);
        assert_eq!(calls[i]["reused"], i != 0);
    }
    for (row, code) in [("[84]", "E_ARITY"), ("[9223372036854775808,1]", "E_ARG")] {
        let err = cli(&["batch", "examples/ratio.a0", "safe_ratio", row], false);
        assert_eq!(err["code"], code);
    }
}

#[test]
fn editor_resolves_unsaved_names_after_supplementary_characters() {
    use a0c::editor::query;
    let src = "fn f renamed:text -> text\r\nx = concat \"😀\" renamed\r\nret renamed\r\nend";
    let reply = query(None, src.into(), 7, (1, 16));
    let symbol = &reply["symbol"];
    assert_eq!(
        symbol["definition"],
        json!({"module":"","line":0,"utf16":5})
    );
    assert_eq!(symbol["hover"]["ownership"], "owned");
    assert_eq!(symbol["hover"]["moves"], json!([["renamed", 3]]));
    assert!(query(None, src.into(), 8, (1, 15))["symbol"].is_null());
    let bad = query(None, src.replacen("renamed", "old", 1), 9, (1, 16));
    assert_eq!(bad["diagnostic"]["span"]["utf16"], 16);
}

#[test]
fn editor_keeps_new_binding_out_of_its_initializer() {
    let src = "enum mode safe:0 raw:1\nfn zero m:mode -> i64\nret 0\nend\n\
               fn main -> i64\nsafe = call zero safe\nret safe\nend";
    let at = |pos| a0c::editor::query(None, src.into(), 1, pos)["symbol"].clone();
    assert!(at((5, 17)).is_null());
    for pos in [(5, 0), (6, 4)] {
        let symbol = at(pos);
        assert_eq!(
            symbol["definition"],
            json!({"module":"","line":5,"utf16":0})
        );
        assert_eq!(symbol["hover"]["type"], "i64");
    }
}

#[test]
fn editor_discards_obsolete_import_diagnostics() {
    use a0c::editor::{Document, query};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let disk = "fn main -> i64\nret 0\nend";
    fs::write(root.join("main"), disk).unwrap();
    let src = "import leaf value as renamed\nfn main -> i64\nx = call renamed\nret x\nend";
    let request = |rev| {
        query(
            Some((root.to_str().unwrap(), "main")),
            src.into(),
            rev,
            (2, 9),
        )
    };
    let mut doc = Document::default();
    fs::write(root.join("leaf"), "fn value -> i64\nret missing\nend").unwrap();
    let old = request(doc.begin());
    assert_eq!(old["diagnostic"]["module"], "leaf");
    fs::write(root.join("leaf"), "fn value -> i64\nret 1\nend").unwrap();
    let latest = request(doc.begin());
    assert!(doc.accept(old).is_none());
    let current = doc.accept(latest).unwrap();
    assert_eq!(
        current["symbol"]["definition"],
        json!({"module":"leaf","line":0,"utf16":3})
    );
    let rev = doc.begin();
    doc.cancel(rev);
    assert!(doc.accept(request(rev)).is_none());
    assert_eq!(fs::read_to_string(root.join("main")).unwrap(), disk);
}

#[test]
fn contract_describes_buffer_updates_and_fold_callbacks() {
    let update = cli(&["contract", "set"], true);
    let set = &update["operations"][0];
    assert_eq!(set["name"], "set");
    assert_eq!(set["arity"], 3);
    assert_eq!(
        set["inputs"],
        json!([
            {"type":"buf","effect":"move"},
            {"type":"i64","effect":"copy"},
            {"type":"i64","effect":"copy"}
        ])
    );
    assert_eq!(set["result"], json!({"type":"buf","effect":"owned"}));
    assert!(
        set["diagnostics"]
            .as_array()
            .unwrap()
            .contains(&json!("E_BOUNDS"))
    );

    let fold = cli(&["contract", "fold"], true);
    let inputs = &fold["operations"][0]["inputs"];
    assert_eq!(inputs[0], json!({"type":"buf","effect":"borrow"}));
    assert_eq!(inputs[2]["role"], "callback");
    assert_eq!(inputs[2]["inputs"], json!(["i64", "i64"]));
    assert_eq!(inputs[2]["result"], "i64");
    assert_eq!(cli(&["contract", "bogus"], false)["code"], "E_OP");
}

#[test]
fn cli_checks_source_and_patch_bytes_before_parsing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input");
    let file = path.to_str().unwrap();
    let dest = dir.path().join("candidate.a0");
    for (args, input) in [
        (vec!["check", file], "fn main -> i64\nret 1\nend"),
        (
            vec![
                "patch",
                "examples/ratio.a0",
                file,
                "-o",
                dest.to_str().unwrap(),
            ],
            include_str!("../examples/change.json"),
        ),
    ] {
        let mut bytes = input.as_bytes().to_vec();
        bytes.resize(1_048_576, b' ');
        fs::write(&path, &bytes).unwrap();
        assert_eq!(cli(&args, true)["ok"], true);
        bytes.push(b' ');
        fs::write(&path, &bytes).unwrap();
        assert_eq!(cli(&args, false)["code"], "E_LIMIT");
        fs::write(&path, [0xff]).unwrap();
        assert_eq!(cli(&args, false)["code"], "E_UTF8");
    }
}

#[test]
fn project_toolchain_file_cannot_redirect_native_builds() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("rust-toolchain.toml"), "invalid toml").unwrap();
    fs::write(dir.path().join("main.a0"), "fn main -> i64\nret 42\nend").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_a0c"))
        .current_dir(dir.path())
        .args(["run", "main.a0", "main"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap()["value"],
        42
    );
}

#[test]
fn variant_resolution_respects_owner_and_pinned_codes() {
    let src = "enum action undo:2 edit:1 select:0\nenum texture edit:1\n\
               fn accept a:action -> action\nret a\nend\n\
               fn main -> action\nx = call accept edit\nret x\nend";
    for (original, invalid, code) in [
        ("undo:2", "undo:1", "E_DUP"),
        ("undo:2", "edit:2", "E_DUP"),
        ("accept edit", "accept missing", "E_UNKNOWN"),
        ("accept edit", "accept action.missing", "E_UNKNOWN"),
        ("accept edit", "accept texture.edit", "E_TYPE"),
        ("accept edit", "accept 1", "E_TYPE"),
    ] {
        rejected(&src.replace(original, invalid), code);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("actions.a0");
    for arg in ["edit", "action.edit"] {
        let program = src.replace("accept edit", &format!("accept {arg}"));
        assert_eq!(
            compile(&program).unwrap().inspect("main").unwrap()["variants"],
            json!([{"enum":"action","variant":"edit","code":1}])
        );
        fs::write(&path, program).unwrap();
        assert_eq!(
            cli(&["run", path.to_str().unwrap(), "main"], true)["value"],
            1
        );
    }
    for arg in ["texture.edit", "3"] {
        assert_eq!(
            cli(&["run", path.to_str().unwrap(), "accept", arg], false)["code"],
            "E_ARG"
        );
    }
}

#[test]
fn match_checks_all_targets_but_runs_only_the_selected_one() {
    let src = "enum mode safe:0 raw:1\n\
               fn zero x:i64 -> i64\nret 0\nend\n\
               fn divide x:i64 -> i64\nv = div 84 x\nret v\nend\n\
               fn main m:mode -> i64\nv = match m raw:divide safe:zero 0\nret v\nend";
    for (original, invalid, code) in [
        ("raw:divide ", "", "E_BRANCH"),
        ("raw:divide", "safe:divide", "E_BRANCH"),
        ("raw:divide", "other:divide", "E_UNKNOWN"),
        (
            "match m raw:divide",
            "match mode.safe raw:missing",
            "E_CALLEE",
        ),
        ("i64\nret 0", "bool\nret true", "E_BRANCH"),
    ] {
        rejected(&src.replace(original, invalid), code);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("match.a0");
    fs::write(&path, src).unwrap();
    let file = path.to_str().unwrap();
    assert_eq!(cli(&["run", file, "main", "safe"], true)["value"], 0);
    assert_eq!(cli(&["run", file, "main", "raw"], false)["code"], "E_ARITH");
}

#[test]
fn match_transfers_buffer_ownership_once() {
    let src = "enum mode keep:0 grow:1\n\
               fn same b:buf -> buf\nret b\nend\n\
               fn more b:buf -> buf\nc = push b 1\nret c\nend\n\
               fn apply m:mode a:buf -> buf\nout = match m keep:same grow:more a\nret out\nend";
    compile(src).unwrap();
    rejected(&src.replace("ret out", "ret a"), "E_MOVED");
}

#[test]
fn desktop_rejects_unknown_actions_and_incompatible_entries() {
    let src = include_str!("../examples/memory.a0");
    for (original, invalid, code) in [
        ("reset remove add", "reset remove save", "E_ACTION"),
        ("fn init ->", "fn init x:i64 ->", "E_DESKTOP"),
        ("payload:i64", "payload:bool", "E_DESKTOP"),
        ("fn view count:i64", "fn view count:i64 x:i64", "E_DESKTOP"),
    ] {
        rejected(&src.replacen(original, invalid, 1), code);
    }
}

#[test]
fn parsing_and_signatures_precede_body_errors() {
    let duplicate = "fn main -> i64\nret true\nend\nfn main -> i64\nret 2";
    assert_eq!(rejected(duplicate, "E_END")["line"], 5);
    assert_eq!(
        rejected(&format!("{duplicate}\nend"), "E_DUP_FN")["line"],
        4
    );
}

#[test]
fn dynamic_inspection_keeps_null_cost_and_patch_inputs() {
    let info = cli(&["inspect", "examples/editor.a0", "assemble"], true);
    assert_eq!(info.get("max_steps"), Some(&Value::Null));
    assert_eq!(info["params"][0], json!(["data", "buf"]));
    assert_eq!(
        info["bindings"][0],
        json!(["total", "i64", "fold data 0 plus"])
    );
}

#[test]
fn rejects_invalid_bindings_before_emission() {
    for (rhs, code) in [
        ("add true 1", "E_TYPE"),
        ("add x 1", "E_UNKNOWN"),
        ("add 1", "E_ARITY"),
        ("get true 0 1", "E_ARITY"),
        ("set true 0", "E_ARITY"),
        ("fold true 0", "E_ARITY"),
        ("branch true main", "E_ARITY"),
        ("call missing", "E_CALLEE"),
        ("call main", "E_CYCLE"),
        ("add 1 2\nx = add x 1", "E_DUP"),
        ("add 1 2;", "E_UNKNOWN"),
    ] {
        rejected(&format!("fn main -> i64\nx = {rhs}\nret x\nend"), code);
    }
    rejected(
        "fn a -> bool\nret true\nend\nfn b -> i64\nret 1\nend\nfn c -> i64\nx = branch true a b\nret x\nend",
        "E_BRANCH",
    );
}

#[test]
fn ownership_is_checked_across_calls_and_returns() {
    let e = rejected("fn f a:buf -> buf\nb = push a 1\nret a\nend", "E_MOVED");
    assert_eq!((&e["moved_at"], &e["line"]), (&json!(2), &json!(3)));
    let e = rejected(
        "fn first a:buf b:buf -> buf\nret a\nend\nfn f x:buf -> buf\ny = call first x x\nret y\nend",
        "E_MOVED",
    );
    assert_eq!((&e["moved_at"], &e["line"]), (&json!(5), &json!(5)));
    assert_eq!(e["related"]["column"], 16);
    assert_eq!(e["span"]["column"], 18);
}

#[test]
fn empty_type_and_field_names_have_no_source_span() {
    for (src, code) in [
        ("fn f x: -> i64\nret 0\nend", "E_TYPE_NAME"),
        (
            "record r x:i64\nfn f -> r\nv = make r :1\nret v\nend",
            "E_FIELD",
        ),
    ] {
        assert_eq!(rejected(src, code).get("span"), Some(&Value::Null));
    }
}

#[test]
fn diagnostics_locate_record_values_and_report_missing_arguments() {
    let src = "# 🦀\r\nrecord r x:i64\r\nfn f -> r\r\n\tval\u{2003}= make r x:x\r\nret val\r\nend";
    let e = rejected(src, "E_UNKNOWN");
    let start = src.rfind('x').unwrap();
    assert_eq!(
        e["span"],
        json!({"start":start,"end":start+1,"line":4,"column":17})
    );
    let e = rejected(&src.replace("x:x", "x:true"), "E_TYPE");
    assert_eq!(e["expected"], "i64");
    assert_eq!(e["actual"], "bool");

    let e = rejected(
        "fn g x:i64 -> i64\nret x\nend\nfn f -> i64\ny = call g\nret y\nend",
        "E_ARITY",
    );
    assert_eq!(e.get("span"), Some(&Value::Null));
    assert_eq!(e["expected"], 1);
    assert_eq!(e["actual"], 0);
}

#[test]
fn editor_state_preserves_data_and_selection() {
    let file = "examples/state.a0";
    assert_eq!(cli(&["run", file, "main"], true)["value"], 34);
    let state = cli(&["run", file, "init"], true)["value"].clone();
    assert_eq!(state, json!({"data":[12,34],"selected":1}));
    assert_eq!(
        cli(&["run", file, "current", &state.to_string()], true)["value"],
        34
    );
    let duplicate = r#"{"data":[12,34],"selected":0,"selected":1}"#;
    assert_eq!(
        cli(&["run", file, "current", duplicate], false)["code"],
        "E_ARG"
    );
    let program = compile(include_str!("../examples/state.a0")).unwrap();
    assert_eq!(program.inspect("init").unwrap()["output"], "state");
    assert_eq!(program.inspect("current").unwrap()["params"][0][1], "state");
    assert_eq!(program.inspect("main").unwrap()["bindings"][0][1], "state");
}

#[test]
fn record_initializers_match_declared_fields_exactly() {
    for (fields, code) in [
        ("data:b", "E_FIELD"),
        ("data:b selected:1 selected:2", "E_FIELD"),
        ("data:b unknown:1", "E_FIELD"),
        ("data:b selected:true", "E_TYPE"),
    ] {
        let src = format!(
            "record state data:buf selected:i64\nfn f b:buf -> state\ns = make state {fields}\nret s\nend"
        );
        rejected(&src, code);
    }
}

#[test]
fn taking_a_buffer_prevents_reuse_of_the_field_or_whole_record() {
    for rhs in ["take s data", "call consume s"] {
        let src = format!(
            "record state data:buf selected:i64\nfn f s:state -> buf\nitems = take s data\n\
             i = read s selected\nagain = {rhs}\nret again\nend\n\
             fn consume s:state -> buf\nitems = take s data\nret items\nend"
        );
        let diag = rejected(&src, "E_MOVED");
        assert_eq!(diag["moved_at"], 3);
        assert_eq!(diag["line"], 5);
    }
}

#[test]
fn inspection_counts_only_the_larger_branch() {
    let p = compile(include_str!("../examples/ratio.a0")).unwrap();
    let f = p.inspect("safe_ratio").unwrap();
    assert_eq!(f["calls"], json!(["divide", "zero"]));
    assert_eq!(f["callers"], json!(["main"]));
    assert_eq!(f["max_steps"], 5);
    assert_eq!(f["max_depth"], 2);
}

#[test]
fn forward_calls_preserve_ratio_results_and_source_order() {
    let src = include_str!("../examples/ratio.a0").replace("\r\n", "\n");
    let mut blocks: Vec<_> = src.trim().split("\n\n").collect();
    blocks.reverse();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reversed.a0");
    fs::write(&path, blocks.join("\n\n")).unwrap();
    let file = path.to_str().unwrap();
    assert_eq!(
        cli(&["check", file], true)["functions"],
        json!(["main", "safe_ratio", "divide", "zero"])
    );
    let info = cli(&["inspect", file, "safe_ratio"], true);
    assert_eq!(info["max_steps"], 5);
    assert_eq!(info["max_depth"], 2);
    assert_eq!(cli(&["run", file, "main"], true)["value"], 42);
}

#[test]
fn unselected_branch_cycle_is_reported_at_a_cycle_member() {
    let diag = rejected(
        "fn main -> i64\nx = call a\nret x\nend\n\
         fn a -> i64\nx = branch true leaf b\nret x\nend\n\
         fn b -> i64\nx = call a\nret x\nend\n\
         fn leaf -> i64\nret 1\nend",
        "E_CYCLE",
    );
    assert!(matches!(diag["function"].as_str(), Some("a" | "b")));
}

#[test]
fn call_depth_includes_the_entry_function() {
    let mut src = String::new();
    for i in 0..63 {
        src.push_str(&format!(
            "fn f{i} -> i64\nx = call f{}\nret x\nend\n",
            i + 1
        ));
    }
    src.push_str("fn f63 -> i64\nret 1\nend\n");
    let info = compile(&src).unwrap().inspect("f0").unwrap();
    assert_eq!(info["max_depth"], 64);
    src.push_str("fn main -> i64\nx = call f0\nret x\nend");
    assert_eq!(rejected(&src, "E_LIMIT")["max_depth"], 65);
}

#[test]
fn rejects_exponential_call_tree_without_running_it() {
    let mut src = String::from("fn f0 -> i64\nret 1\nend\n");
    for i in 0..20 {
        src.push_str(&format!(
            "fn f{} -> i64\na = call f{i}\nb = call f{i}\nret a\nend\n",
            i + 1
        ));
    }
    let diag = rejected(&src, "E_LIMIT");
    assert!(diag["max_steps"].as_u64().unwrap() > 1_000_000);
}

#[test]
fn patch_is_local_and_rechecks_the_whole_program() {
    let src = "fn f -> i64\r\n  x =  add  1 2  # wynik\r\n  ret x\r\nend";
    let mut edit = json!({"function":"f","binding":"x","expect":"add 1 2","replace":"sub 1 2"});
    let updated = patch(src, &edit).unwrap();
    assert_eq!(updated, src.replace("add  1 2", "sub 1 2"));
    assert_eq!(patch(&updated, &edit).unwrap_err()["code"], "E_STALE");
    for (rhs, code) in [("eq 1 2", "E_TYPE"), ("add 1 2\ny = buf", "E_EDIT")] {
        edit["replace"] = json!(rhs);
        assert_eq!(patch(src, &edit).unwrap_err()["code"], code);
    }
}

#[test]
fn native_build_and_guarded_division_preserve_previous_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join(format!("ratio{}", env::consts::EXE_SUFFIX));
    let candidate = dir.path().join("candidate.a0");
    let file = candidate.to_str().unwrap();
    let src = "examples/ratio.a0";
    cli(&["build", src, "-o", exe.to_str().unwrap()], true);
    cli(&["patch", src, "examples/change.json", "-o", file], true);
    assert_eq!(cli(&["run", file, "main"], true)["value"], 0);
    assert_eq!(
        cli(&["build", file, "-o", exe.to_str().unwrap()], false)["code"],
        "E_EXISTS"
    );
    fs::write(file, b"existing output").unwrap();
    assert_eq!(
        cli(&["patch", src, "examples/change.json", "-o", file], false)["code"],
        "E_EXISTS"
    );
    assert_eq!(fs::read(file).unwrap(), b"existing output");
    let result = Command::new(&exe).output().unwrap();
    assert!(result.status.success());
    assert_eq!(String::from_utf8(result.stdout).unwrap().trim(), "42");
}

#[test]
fn lookup_and_recovery_preserve_selection_and_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lookup.a0");
    let file = path.to_str().unwrap();
    fs::write(
        &path,
        "record state data:buf selected:option<i64> item:result<i64>
fn probe b:buf i:i64 -> state
  selected = lookup b i
  item = try_get b i
  s = make state data:b selected:selected item:item
  ret s
end
fn handle s:state -> buf
  selected = read s selected
  item = read s item
  b = take s data
  x = unwrap_or selected 42
  y = recover item 99
  c = push b x
  d = push c y
  ret d
end",
    )
    .unwrap();
    for (i, value, expected) in [
        ("0", json!(0), json!([0, -1, 0, 0])),
        ("1", json!(-1), json!([0, -1, -1, -1])),
        ("2", Value::Null, json!([0, -1, 42, 99])),
    ] {
        let state = &cli(&["run", file, "probe", "[0,-1]", i], true)["value"];
        let item = if value.is_null() {
            json!("E_BOUNDS")
        } else {
            value.clone()
        };
        assert_eq!(state, &json!({"data":[0,-1],"selected":value,"item":item}));
        assert_eq!(
            cli(&["run", file, "handle", &state.to_string()], true)["value"],
            expected
        );
    }
}

#[test]
fn alternatives_require_matching_handlers() {
    for (op, wrong, right) in [
        ("lookup", "recover", "unwrap_or"),
        ("try_get", "unwrap_or", "recover"),
    ] {
        let prefix = format!("fn f b:buf -> i64\nx = {op} b 0\n");
        rejected(&format!("{prefix}ret 0\nend"), "E_UNHANDLED");
        for expr in [format!("{wrong} x 0"), format!("{right} x b")] {
            rejected(&format!("{prefix}y = {expr}\nret y\nend"), "E_TYPE");
        }
    }
}

#[test]
fn buffer_reads_borrow_and_check_both_bounds() {
    let src = "examples/ownership.a0";
    assert_eq!(cli(&["run", src, "samples"], true)["value"], 10);
    for index in ["-1", "2"] {
        assert_eq!(
            cli(&["run", src, "read", "[1,2]", index], false)["code"],
            "E_BOUNDS"
        );
    }
}

#[test]
fn set_requires_an_integer_value_and_consumes_the_buffer() {
    rejected("fn f b:buf -> buf\nx = set b 0 true\nret x\nend", "E_TYPE");
    let diag = rejected(
        "fn f two:buf -> i64\nedited = set two 1 77\nn = len two\nret n\nend",
        "E_MOVED",
    );
    assert_eq!(diag["moved_at"], 2);
    assert_eq!(diag["line"], 3);
}

#[test]
fn borrowed_calls_leave_the_owner_available_for_set() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("borrow.a0");
    fs::write(
        &path,
        "fn size x:&buf -> i64
  n = len x
  ret n
end
fn total x:&buf y:&buf -> i64
  a = call size x
  b = call size y
  n = add a b
  ret n
end
fn edit data:buf -> buf
  n = branch false total total data data
  m = call size data
  v = add n m
  out = set data 0 v
  ret out
end",
    )
    .unwrap();
    assert_eq!(
        cli(&["run", path.to_str().unwrap(), "edit", "[9,8]"], true)["value"],
        json!([6, 8])
    );
}

#[test]
fn borrowed_buffers_cannot_escape_or_move_during_the_call() {
    for (params, borrow, owned) in [("a:&buf b:buf", 0, 2), ("a:buf b:&buf", 2, 0)] {
        for op in ["call f", "branch true f f"] {
            let src = format!(
                "fn f {params} -> i64\nret 0\nend\nfn g x:buf -> i64\nr = {op} x x\nret r\nend"
            );
            let start = src.find("x x").unwrap();
            let diag = rejected(&src, "E_MOVED");
            assert_eq!(diag["span"]["start"], start + borrow);
            assert_eq!(diag["related"]["start"], start + owned);
        }
    }
    rejected("fn f x:&buf -> buf\nret x\nend", "E_TYPE");
    rejected(
        "record r data:buf\nfn f x:&buf -> r\nv = make r data:x\nret v\nend",
        "E_TYPE",
    );
}

#[test]
fn set_replaces_one_existing_element() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("set.a0");
    fs::write(
        &src,
        "fn edit data:buf index:i64 -> buf
  edited = set data index 77
  ret edited
end
fn main -> i64
  empty = buf
  one = push empty 12
  two = push one 34
  edited = set two 1 77
  value = get edited 1
  ret value
end",
    )
    .unwrap();
    let file = src.to_str().unwrap();
    assert_eq!(cli(&["run", file, "main"], true)["value"], 77);
    assert_eq!(
        cli(&["run", file, "edit", "[12,34]", "1"], true)["value"],
        json!([12, 77])
    );
    for (data, index) in [("[12,34]", "-1"), ("[12,34]", "2"), ("[]", "0")] {
        let diag = cli(&["run", file, "edit", data, index], false);
        assert_eq!(diag["code"], "E_BOUNDS", "{data} at {index}: {diag}");
        assert_eq!(diag["stage"], "runtime");
    }
}

#[test]
fn trace_keeps_failure_frames_after_the_event_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trace.a0");
    fs::write(
        &path,
        "fn main data:buf -> i64
  seed = branch true safe dead
  total = fold data seed sum
  ret total
end
fn safe -> i64
  ret 0
end
fn dead -> i64
  bad = div 1 0
  ret bad
end
fn sum acc:i64 item:i64 -> i64
  next = add acc item
  ret next
end",
    )
    .unwrap();
    let file = path.to_str().unwrap();
    let mut items = vec![1_i64; 30];
    let result = cli(&["trace", file, "main", &json!(items).to_string()], true);
    assert_eq!(result["value"], 30);
    let site = |function: &str, binding: &str, line: usize| json!({"function":function,"binding":binding,"line":line});
    let caller = site("main", "total", 3);
    let add = site("sum", "next", 14);
    let mut events = vec![
        site("main", "seed", 2),
        site("safe", "ret", 7),
        caller.clone(),
    ];
    for _ in 0..30 {
        events.extend([add.clone(), site("sum", "ret", 15)]);
    }
    events.push(site("main", "ret", 4));
    assert_eq!(result["trace"], json!({"events":events,"truncated":false}));

    items.extend([1, i64::MAX]);
    let input = json!(items).to_string();
    events[63] = add.clone();
    for mode in ["run", "trace"] {
        let error = cli(&[mode, file, "main", &input], false);
        assert_eq!(error["code"], "E_ARITH");
        assert_eq!(error["site"], add);
        assert_eq!(error["frames"], json!([add, caller]));
        if mode == "trace" {
            assert_eq!(error["trace"], json!({"events":events,"truncated":true}));
        } else {
            assert!(error.get("trace").is_none());
        }
    }
}

#[test]
fn fold_borrows_in_order_and_propagates_errors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fold.a0");
    fs::write(
        &path,
        "fn digits data:buf seed:i64 -> i64
  result = fold data seed digit
  size = len data
  ret result
end
fn digit acc:i64 item:i64 -> i64
  shifted = mul acc 10
  result = add shifted item
  ret result
end
fn overflow data:buf -> i64
  result = fold data 9223372036854775807 sum
  ret result
end
fn sum acc:i64 item:i64 -> i64
  result = add acc item
  ret result
end",
    )
    .unwrap();
    let file = path.to_str().unwrap();
    for (data, seed, expected) in [("[]", "47", 47), ("[1,2,3]", "0", 123)] {
        assert_eq!(
            cli(&["run", file, "digits", data, seed], true)["value"],
            expected
        );
    }
    assert_eq!(
        cli(&["run", file, "overflow", "[1]"], false)["code"],
        "E_ARITH"
    );
}

#[test]
fn fold_checks_step_signatures_and_cycles() {
    rejected(
        "fn f data:buf -> i64\nx = fold data 0 f\nret x\nend",
        "E_TYPE",
    );
    rejected(
        "fn f acc:i64 x:i64 -> i64\na = buf\nb = fold a acc f\nret b\nend",
        "E_CYCLE",
    );
}

#[test]
fn two_folds_share_the_exact_entry_budget() {
    // Ten main steps plus two iterations at 1 + 499,994 steps each.
    let mut src = String::from(
        "fn main -> i64
  a = buf
  b = push a 1
  x = fold b 42 f0
  y = fold b x f0
  n = len b
  missing = lookup b n
  fallback = unwrap_or missing y
  error = try_get b n
  answer = recover error fallback
  ret answer
end\n",
    );
    append_step_chain(&mut src, 499_994);
    check_budget(src);
}

#[test]
fn integer_filter_preserves_input_and_lookup_presence() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("collections.a0");
    let source = "record report input:buf matches:buf zero:option<i64> missing:option<i64>
fn main input:buf -> report
matches = call keep input
zero = lookup input 3
missing = lookup input -1
result = make report input:input matches:matches zero:zero missing:missing
ret result
end
fn keep input:&buf -> buf
matches = filter input 3
ret matches
end";
    fs::write(&path, source).unwrap();
    let program = compile(source).unwrap();
    assert!(program.inspect("main").unwrap()["max_steps"].is_null());
    let file = path.to_str().unwrap();
    assert_eq!(
        cli(&["run", file, "main", "[3,1,3,0]"], true)["value"],
        json!({"input":[3,1,3,0],"matches":[3,3],"zero":0,"missing":null})
    );
    for data in ["[]", "[1,2]"] {
        assert_eq!(cli(&["run", file, "keep", data], true)["value"], json!([]));
    }
}

#[test]
fn text_buffers_preserve_unicode_controls_and_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("collections.a0");
    fs::write(
        &path,
        r#"record report input:buf<text> appended:buf<text> kept:buf<text> item:text
fn main input:buf<text> -> report
appended = call append input
kept = text_filter input "\u00e9"
item = text_get input 0
report = make report input:input appended:appended kept:kept item:item
ret report
end
fn append input:&buf<text> -> buf<text>
appended = text_append input "尾"
ret appended
end
fn first input:&buf<text> -> text
item = text_get input 0
ret item
end"#,
    )
    .unwrap();
    let file = path.to_str().unwrap();
    let control = "😀\u{7}\n\\\"";
    let input = json!([control, "é", "e\u{301}", "", "é"]);
    assert_eq!(
        cli(&["run", file, "main", &input.to_string()], true)["value"],
        json!({
            "input": input,
            "appended": [control, "é", "e\u{301}", "", "é", "尾"],
            "kept": ["é", "é"],
            "item": control
        })
    );
    assert_eq!(cli(&["run", file, "first", r#"[""]"#], true)["value"], "");
    assert_eq!(
        cli(&["run", file, "first", "[]"], false)["code"],
        "E_BOUNDS"
    );
    assert_eq!(cli(&["run", file, "first", "[0]"], false)["code"], "E_ARG");
}

#[test]
fn text_buffer_growth_checks_count_and_utf8_byte_limits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("collections.a0");
    let mut source = String::from(
        "fn append input:&buf<text> -> i64
result = text_append input \"\"
size = text_len result
ret size
end
fn bytes suffix:text -> i64
s0 = concat \"😀\" \"\"
",
    );
    for i in 0..18 {
        source.push_str(&format!("s{} = concat s{i} s{i}\n", i + 1));
    }
    source.push_str(
        "empty = text_buf
full = text_append empty s18
result = text_append full suffix
size = text_len result
ret size
end",
    );
    fs::write(&path, source).unwrap();
    let file = path.to_str().unwrap();
    let below = json!(vec![""; 4_095]).to_string();
    let full = json!(vec![""; 4_096]).to_string();
    let over = json!(vec![""; 4_097]).to_string();
    assert_eq!(cli(&["run", file, "append", &below], true)["value"], 4_096);
    let growth = cli(&["run", file, "append", &full], false);
    assert_eq!(growth["code"], "E_LIMIT");
    assert_eq!(growth["site"]["binding"], "result");
    assert_eq!(cli(&["run", file, "append", &over], false)["code"], "E_ARG");
    assert_eq!(cli(&["run", file, "bytes", r#""""#], true)["value"], 2);
    let growth = cli(&["run", file, "bytes", r#""a""#], false);
    assert_eq!(growth["code"], "E_LIMIT");
    assert_eq!(growth["site"]["binding"], "result");
}

#[test]
fn text_buffer_fields_round_trip_and_can_be_taken_only_once() {
    let source = "record packet items:buf<text>
fn main p:packet -> packet
  items = take p items
  picked = text_filter items \"😀\"
  result = make packet items:picked
  ret result
end";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("text_collection.a0");
    fs::write(&path, source).unwrap();
    let file = path.to_str().unwrap();
    for (input, expected) in [
        (
            json!({"items":["😀","", "😀"]}),
            json!({"items":["😀","😀"]}),
        ),
        (json!({"items":[""]}), json!({"items":[]})),
    ] {
        assert_eq!(
            cli(&["run", file, "main", &input.to_string()], true)["value"],
            expected
        );
    }
    let mistyped = cli(&["run", file, "main", r#"{"items":[0]}"#], false);
    assert_eq!(mistyped["code"], "E_ARG");
    rejected(
        &source.replace("picked = text_filter items \"😀\"", "picked = take p items"),
        "E_MOVED",
    );
}

#[test]
fn text_buffer_operations_do_not_allocate_owned_literals_for_borrowed_text() {
    let program = compile(
        r#"fn append data:&buf<text> -> buf<text>
  result = text_append data "é\u0000\""
  ret result
end
fn filter data:&buf<text> -> buf<text>
  result = text_filter data "é\u0000\""
  ret result
end"#,
    )
    .unwrap();
    // Only the checked buffer and string reservations may allocate at runtime.
    let rust = program.rust();
    assert!(!rust.contains("String::from"), "{rust}");
    assert!(rust.contains("try_reserve_exact"), "{rust}");
}

#[test]
fn text_buffer_borrows_cannot_escape_or_overlap_a_transfer() {
    rejected("fn f x:&buf<text> -> buf<text>\nret x\nend", "E_TYPE");
    rejected("fn f x:buf -> text\ny = text_get x 0\nret y\nend", "E_TYPE");
    for (params, value) in [
        ("a:&buf<text> b:buf<text>", "b"),
        ("a:buf<text> b:&buf<text>", "a"),
    ] {
        let src = format!(
            "fn f x:buf<text> -> buf<text>\ny = call g x x\nret y\nend\n\
             fn g {params} -> buf<text>\nret {value}\nend"
        );
        rejected(&src, "E_MOVED");
    }
}

#[test]
fn filter_charges_each_visited_item_against_the_entry_budget() {
    let mut src = String::from(
        "fn main -> i64
a = buf
b = push a 3
kept = filter b 9
answer = call f0 42 0
ret answer
end
",
    );
    // Five entry steps and one visited item, even though no item matches.
    append_step_chain(&mut src, 999_994);
    check_budget(src);
}

#[test]
fn find_stops_at_first_match_and_borrows_input() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("find.a0");
    fs::write(
        &path,
        "fn search data:&buf -> option<i64>
  answer = find data matches
  n = len data
  ret answer
end
fn matches item:i64 -> bool
  q = div 6 item
  yes = eq q 2
  ret yes
end",
    )
    .unwrap();
    let file = path.to_str().unwrap();
    for (data, expected) in [
        ("[]", Value::Null),
        ("[1,2]", Value::Null),
        ("[3,0]", json!(3)),
        ("[1,2,3]", json!(3)),
    ] {
        let result = cli(&["run", file, "search", data], true);
        assert_eq!(result.get("value"), Some(&expected));
    }
    assert_eq!(
        cli(&["run", file, "search", "[0,3]"], false)["code"],
        "E_ARITH"
    );
}

#[test]
fn find_and_nested_fold_share_the_exact_entry_budget() {
    let mut src = String::from(
        "fn main -> i64
  a = buf
  empty = find a matches
  seed = unwrap_or empty 42
  b = push a seed
  found = find b matches
  answer = unwrap_or found 0
  ret answer
end
fn matches item:i64 -> bool
  a = buf
  b = push a item
  x = fold b item f0
  yes = eq x item
  ret yes
end\n",
    );
    // Seven main steps, five predicate steps and two visited items.
    append_step_chain(&mut src, 999_986);
    check_budget(src);
}

fn append_step_chain(src: &mut String, mut cost: usize) {
    for i in 0.. {
        src.push_str(&format!("fn f{i} acc:i64 item:i64 -> i64\n"));
        // Two child calls and a return cost 2 * child + 3. Pad odd remainders.
        if cost < 5 {
            for j in 1..cost {
                src.push_str(&format!("p{j} = add acc 0\n"));
            }
            src.push_str("ret acc\nend\n");
            break;
        }
        let next = i + 1;
        src.push_str(&format!(
            "x = call f{next} acc item\ny = call f{next} x item\n"
        ));
        if cost.is_multiple_of(2) {
            src.push_str("pad = add acc 0\n");
        }
        src.push_str("ret y\nend\n");
        cost = (cost - 3) / 2;
    }
}

fn check_budget(mut src: String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("budget.a0");
    let file = path.to_str().unwrap();
    for ok in [true, false] {
        if !ok {
            src = src.replacen("ret answer", "extra = len b\nret answer", 1);
        }
        fs::write(&path, &src).unwrap();
        let result = cli(&["run", file, "main"], ok);
        let traced = cli(&["trace", file, "main"], ok);
        assert_eq!(traced["trace"]["truncated"], true);
        if ok {
            assert_eq!(traced["value"], 42);
        } else {
            assert_eq!(traced["code"], "E_LIMIT");
            assert_eq!(traced["site"]["binding"], "ret");
        }
        let exe = dir
            .path()
            .join(format!("budget{ok}{}", env::consts::EXE_SUFFIX));
        cli(&["build", file, "-o", exe.to_str().unwrap()], true);
        let native = Command::new(exe).output().unwrap();
        if ok {
            assert_eq!(result["value"], 42);
            assert!(native.status.success());
            assert_eq!(String::from_utf8(native.stdout).unwrap().trim(), "42");
        } else {
            assert_eq!(result["code"], "E_LIMIT");
            assert_eq!(result["stage"], "runtime");
            assert_eq!(native.status.code(), Some(2));
            assert_eq!(String::from_utf8(native.stderr).unwrap().trim(), "E_LIMIT");
        }
    }
}

#[test]
fn errors_are_identical_with_and_without_optimization() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("overflow.a0");
    let exe = dir
        .path()
        .join(format!("overflow{}", env::consts::EXE_SUFFIX));
    fs::write(
        &src,
        "fn main -> i64\nx = rem -9223372036854775808 -1\nret x\nend",
    )
    .unwrap();
    let file = src.to_str().unwrap();
    assert_eq!(cli(&["run", file, "main"], false)["code"], "E_ARITH");
    cli(&["build", file, "-o", exe.to_str().unwrap()], true);
    let result = Command::new(&exe).output().unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert_eq!(String::from_utf8(result.stderr).unwrap().trim(), "E_ARITH");
}

#[test]
fn text_patch_and_record_round_trip() {
    let source = r#"record label body:text
fn create -> label
s = concat "" "a # b" # keep
v = make label body:s
ret v
end
fn echo v:label -> label
ret v
end
fn counts -> i64
s = concat "" "\ud83d\ude00"
b = bytes s
n = scalars s
t = mul b 10
r = add t n
ret r
end"#;
    let program = compile(source).unwrap();
    assert_eq!(program.inspect("create").unwrap()["bindings"][0][1], "text");
    let edit = json!({"function":"create","binding":"s","expect":r#"concat "" "a # b""#,
        "replace":r#"concat "a # b" "=\"Łódź 世界\n\\""#});
    let updated = patch(source, &edit).unwrap();
    assert!(updated.contains(r#"\\" # keep"#));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("text.a0");
    fs::write(&path, updated).unwrap();
    let file = path.to_str().unwrap();
    for (entry, expected) in [
        ("create", json!({"body":"a # b=\"Łódź 世界\n\\"})),
        ("counts", json!(41)),
    ] {
        assert_eq!(cli(&["run", file, entry], true)["value"], expected);
    }
    for value in ["", "a:b"] {
        let record = json!({"body":value});
        assert_eq!(
            cli(&["run", file, "echo", &record.to_string()], true)["value"],
            record
        );
    }
    let duplicate = r#"{"body":"a","b\u006fdy":"b"}"#;
    assert_eq!(
        program.executable("echo", &[duplicate.into()]).unwrap_err()["code"],
        "E_ARG"
    );
}

#[test]
fn text_errors_locate_literals_and_reject_double_moves() {
    let source = "fn f -> text\nret \"a # b\nend";
    let diag = rejected(source, "E_TEXT");
    assert_eq!(diag["span"]["start"], source.find('"').unwrap());
    rejected(
        "record label body:text\nfn f s:text -> text\nv = make label body:s\nret s\nend",
        "E_MOVED",
    );
}

#[test]
fn text_concat_rejects_one_byte_above_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("limit.a0");
    let mut source = String::from("fn grow -> text\ns0 = concat \"😀\" \"\"\n");
    for i in 0..18 {
        source.push_str(&format!("s{} = concat s{i} s{i}\n", i + 1));
    }
    source.push_str("over = concat s18 \"x\"\nret over\nend");
    fs::write(
        &path,
        source
            .replace(
                "over = concat s18 \"x\"\nret over",
                "size = bytes s18\nret size",
            )
            .replace("-> text", "-> i64"),
    )
    .unwrap();
    assert_eq!(
        cli(&["run", path.to_str().unwrap(), "grow"], true)["value"],
        1048576
    );
    fs::write(&path, source).unwrap();
    let diag = cli(&["run", path.to_str().unwrap(), "grow"], false);
    assert_eq!(diag["code"], "E_LIMIT");
}

#[test]
fn project_diamond_keeps_helpers_private_and_loads_leaf_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("leaf"), "fn value -> i64\nret 21\nend").unwrap();
    for file in ["left", "right"] {
        fs::write(
            root.join(file),
            "import leaf value as read\nfn helper -> i64\nx = call read\nret x\nend\n\
             fn get -> i64\nx = call helper\nret x\nend",
        )
        .unwrap();
    }
    fs::write(
        root.join("main"),
        "import left get as a\nimport right get as b\nfn main -> i64\n\
         x = call a\ny = call b\nz = add x y\nret z\nend",
    )
    .unwrap();
    let program = a0c::project(root.to_str().unwrap(), "main").unwrap();
    assert_eq!(
        program.summary()["functions"],
        json!([
            "leaf::value",
            "left::helper",
            "left::get",
            "right::helper",
            "right::get",
            "main::main"
        ])
    );
    assert_eq!(
        program.inspect("leaf::value").unwrap()["callers"],
        json!(["left::helper", "right::helper"])
    );
    let entry = program.inspect("main").unwrap();
    assert_eq!(entry["span"]["module"], "main");
    assert_eq!(entry["span"]["line"], 3);
    assert_eq!(entry["calls"], json!(["left::get", "right::get"]));
}

#[test]
fn project_library_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let ratio = include_str!("../examples/local/ratio.a0");
    fs::write(root.join("ratio"), ratio).unwrap();
    fs::write(root.join("copy"), ratio).unwrap();
    fs::write(root.join("new"), ratio.replace("@v1", "@v2")).unwrap();
    fs::write(root.join("plain"), "fn f -> i64\nret 0\nend").unwrap();
    for (file, header) in [
        ("bare", "library"),
        ("twice", "library other@v1 f\nlibrary other@v1 f"),
        ("invalid", "library other@v1 Bad"),
    ] {
        fs::write(
            root.join(file),
            format!("{header}\nfn f -> i64\nret 0\nend"),
        )
        .unwrap();
    }
    fs::write(
        root.join("loop"),
        "library cycle@v1 f\nimport main main\nfn f -> i64\nret 0\nend",
    )
    .unwrap();
    for (import, code) in [
        ("ratio ratio@v2 safe_ratio", "E_LIBRARY"),
        ("ratio ratio@v1 divide", "E_IMPORT"),
        ("ratio safe_ratio", "E_LIBRARY"),
        ("plain other@v1 f", "E_LIBRARY"),
        ("bare other@v1 f", "E_LIBRARY"),
        ("twice other@v1 f", "E_LIBRARY"),
        ("invalid other@v1 f", "E_LIBRARY"),
        ("copy ratio@v1 safe_ratio", "E_LIBRARY"),
        ("new ratio@v2 safe_ratio", "E_LIBRARY"),
        ("missing other@v1 f", "E_IO"),
        ("loop cycle@v1 f", "E_MODULE_CYCLE"),
    ] {
        fs::write(
            root.join("main"),
            format!("import ratio ratio@v1 safe_ratio as first\nimport {import}\nfn main -> i64\nret 0\nend"),
        )
        .unwrap();
        let err = a0c::project(root.to_str().unwrap(), "main").err().unwrap();
        assert_eq!(err["code"], code, "{import}: {err}");
    }
}

#[test]
fn project_errors_point_into_the_importing_module() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main"),
        "import lib f\nfn main -> i64\nret 1\nend",
    )
    .unwrap();
    fs::write(root.join("leaf"), "fn g -> i64\nret 0\nend").unwrap();
    for (line, code) in [
        ("import ../leaf g", "E_PATH"),
        ("import absent g", "E_IO"),
        ("import main main", "E_MODULE_CYCLE"),
        ("import leaf missing", "E_IMPORT"),
        ("import leaf g as f", "E_DUP_FN"),
        ("fn f -> i64\nret 2\nend", "E_DUP_FN"),
    ] {
        let src = if line.starts_with("fn") {
            format!("fn f -> i64\nret 1\nend\n{line}")
        } else {
            format!("\n{line}\nfn f -> i64\nret 1\nend")
        };
        fs::write(root.join("lib"), src).unwrap();
        let err = a0c::project(root.to_str().unwrap(), "main").err().unwrap();
        assert_eq!(err["code"], code, "{err}");
        assert_eq!(err["module"], "lib");
        assert_eq!(err["span"]["module"], "lib");
        assert_eq!(
            err["span"]["line"],
            if line.starts_with("fn") { 4 } else { 2 }
        );
    }
}

#[test]
fn project_errors_locate_declarations_after_imports_and_comments() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("main"),
        "import lib f\nfn main -> i64\nret 1\nend",
    )
    .unwrap();
    fs::write(
        root.join("leaf"),
        "record state x:i64\nfn g -> i64\nret 0\nend",
    )
    .unwrap();
    for (decl, code, token) in [
        ("record state y:i64", "E_DUP", "state"),
        ("enum state ready:0", "E_DUP", "state"),
        ("desktop meter reset remove add", "E_IMPORT", "desktop"),
    ] {
        let src = format!("# state\nimport leaf g\n{decl}\nfn f -> i64\nret 1\nend");
        fs::write(root.join("lib"), &src).unwrap();
        let err = a0c::project(root.to_str().unwrap(), "main").err().unwrap();
        assert_eq!(err["code"], code, "{err}");
        assert_eq!(err["module"], "lib");
        assert_eq!(err["line"], 3);
        let span = &err["span"];
        assert_eq!(span["module"], "lib");
        assert_eq!(span["line"], 3);
        let start = src.rfind(token).unwrap();
        assert_eq!(span["start"], start);
        assert_eq!(span["end"], start + token.len());
    }
}

#[test]
fn fmt_preserves_literals_comments_and_blank_lines() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("f.a0");
    let path = file.to_str().unwrap();
    let literal = r#""a  # \" \\ b""#;
    let src = format!("fn\tf -> text\r\n \t\r\nret   {literal}#  note  \r\nend");
    fs::write(path, &src).unwrap();
    assert_eq!(cli(&["fmt", "--check", path], false)["code"], "E_FORMAT");
    let out = Command::new(env!("CARGO_BIN_EXE_a0c"))
        .args(["fmt", path])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(fs::read_to_string(path).unwrap(), src);
    let formatted = String::from_utf8(out.stdout).unwrap();
    assert!(formatted.contains(&format!("\n\n  ret {literal} #  note  \n")));
    assert!(formatted.ends_with("end\n"));
    fs::write(path, formatted).unwrap();
    assert_eq!(cli(&["fmt", "--check", path], true)["formatted"], true);

    let invalid = "fn f -> text\nret \"oops\nend";
    fs::write(path, invalid).unwrap();
    for args in [vec!["fmt", path], vec!["fmt", "--check", path]] {
        assert_eq!(cli(&args, false)["code"], "E_TEXT");
        assert_eq!(fs::read_to_string(path).unwrap(), invalid);
    }
}

#[test]
fn fmt_is_stable_when_comment_ends_in_carriage_return() {
    for tail in ["\r", "\r\r\n"] {
        let src = format!("fn f -> i64\nret 1\nend #x{tail}");
        let once = a0c::format_source(&src).unwrap();
        assert!(once.ends_with("#x\r\r\n"));
        assert_eq!(a0c::format_source(&once).unwrap(), once);
    }
}

#[test]
fn fmt_checks_byte_limit_after_indentation() {
    let mut src = String::from("fn f -> i64\nret 1\nend #");
    src.push_str(&"x".repeat(a0c::MAX_SOURCE_BYTES - src.len() - 3));
    assert_eq!(
        a0c::format_source(&src).unwrap().len(),
        a0c::MAX_SOURCE_BYTES
    );
    src.push('x');
    assert_eq!(a0c::format_source(&src).unwrap_err()["code"], "E_LIMIT");
}

#[test]
fn test_discovery_filters_signatures_and_runs_editor_regression() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.a0");
    fs::write(&path, "fn test_arg x:bool -> bool\nret x\nend\nfn test_number -> i64\nret 1\nend\nfn helper -> bool\nret false\nend").unwrap();
    for (file, count) in [(path.to_str().unwrap(), 0), ("examples/editor.a0", 1)] {
        let summary = cli(&["test", file], true);
        assert_eq!(summary["total"], count);
        assert_eq!(summary["passed"], count);
        assert_eq!(summary["failed"], 0);
        assert_eq!(summary["failures"], json!([]));
    }
}

#[test]
fn test_failures_preserve_order_and_each_case_gets_a_fresh_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("suite.a0");
    let file = path.to_str().unwrap();
    let mut src = String::from(
        "fn test_z -> bool
ret true
end
fn test_false -> bool
ret false
end
fn test_after -> bool
ret true
end
",
    );
    fs::write(file, &src).unwrap();
    let summary = cli(&["test", file], false);
    assert_eq!(summary["total"], 3);
    assert_eq!(summary["passed"], 2);
    assert_eq!(summary["failed"], 1);
    assert_eq!(summary["failures"][0]["code"], "E_ASSERT");

    src.push_str(
        "fn test_error -> bool
x = div 1 0
ok = eq x 1
ret ok
end
fn test_budget -> bool
a = buf
b = push a 1
x = fold b 1 f0
ok = eq x 1
ret ok
end
fn test_a -> bool
ret true
end
",
    );
    append_step_chain(&mut src, 999_995);
    fs::write(file, src).unwrap();
    let summary = cli(&["test", file], false);
    assert_eq!(summary["code"], "E_TEST", "{summary}");
    assert_eq!(summary["total"], 6);
    assert_eq!(summary["passed"], 3);
    assert_eq!(summary["failed"], 3);
    let failures = summary["failures"].as_array().unwrap();
    assert_eq!(failures.len(), 3);
    for (failure, (name, line, code)) in failures.iter().zip([
        ("test_false", 4, "E_ASSERT"),
        ("test_error", 10, "E_ARITH"),
        ("test_budget", 15, "E_LIMIT"),
    ]) {
        assert_eq!(failure["function"], name);
        assert_eq!(failure["line"], line);
        assert_eq!(failure["path"], file);
        assert_eq!(failure["code"], code);
    }
}

#[test]
fn decimal_precision_and_signed_rounding() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("numbers.a0");
    let file = path.to_str().unwrap();
    fs::write(
        &path,
        "fn parse s:text p:i64 -> i64
v = parse_decimal s p
ret v
end
fn show v:i64 p:i64 -> text
s = format_decimal v p
ret s
end
fn ratio v:i64 n:i64 d:i64 -> i64
x = scale v n d
ret x
end
fn legacy -> i64
q = div -5 2
r = rem -5 2
x = mul q 10
y = add x r
ret y
end",
    )
    .unwrap();
    for (input, places, value, formatted) in [
        (
            "-9223372036854775808",
            "0",
            i64::MIN,
            "-9223372036854775808",
        ),
        ("9223372036854775807", "0", i64::MAX, "9223372036854775807"),
        (
            "-9.223372036854775808",
            "18",
            i64::MIN,
            "-9.223372036854775808",
        ),
        ("+000.5", "2", 50, "0.50"),
        ("-0.00", "2", 0, "0.00"),
    ] {
        assert_eq!(
            cli(
                &["run", file, "parse", &json!(input).to_string(), places],
                true
            )["value"],
            value
        );
        assert_eq!(
            cli(&["run", file, "show", &value.to_string(), places], true)["value"],
            formatted
        );
    }
    for input in [
        "",
        "+",
        ".1",
        "1.",
        " 1",
        "1e2",
        "1.000",
        "92233720368547758.08",
        "-92233720368547758.09",
    ] {
        assert_eq!(
            cli(
                &["run", file, "parse", &json!(input).to_string(), "2"],
                false
            )["code"],
            "E_ARITH"
        );
    }
    for p in ["-1", "19"] {
        assert_eq!(
            cli(&["run", file, "parse", "\"0\"", p], false)["code"],
            "E_ARITH"
        );
        assert_eq!(
            cli(&["run", file, "show", "0", p], false)["code"],
            "E_ARITH"
        );
    }
    for (v, n, d, expected) in [
        (5, 1, 2, 3),
        (-5, 1, 2, -3),
        (5, 1, -2, -3),
        (-5, 1, -2, 3),
        (4, 1, -3, -1),
        (i64::MIN, i64::MIN, i64::MIN, i64::MIN),
    ] {
        assert_eq!(
            cli(
                &[
                    "run",
                    file,
                    "ratio",
                    &v.to_string(),
                    &n.to_string(),
                    &d.to_string()
                ],
                true
            )["value"],
            expected
        );
    }
    for (v, d) in [("1", "0"), ("-9223372036854775808", "-1")] {
        assert_eq!(
            cli(&["run", file, "ratio", v, "1", d], false)["code"],
            "E_ARITH"
        );
    }
    assert_eq!(cli(&["run", file, "legacy"], true)["value"], -21);
}

#[test]
fn slice_deduplicates_project_paths_and_excludes_unused_imports() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for file in ["leaf", "unused"] {
        fs::write(root.join(file), "fn value -> i64\nret 21\nend").unwrap();
    }
    for file in ["left", "right"] {
        fs::write(
            root.join(file),
            "import leaf value as read\nfn get -> i64\nx = call read\nret x\nend",
        )
        .unwrap();
    }
    fs::write(root.join("main"), "import left get as a\nimport right get as b\nimport unused value as skip\nfn main -> i64\nx = call b\ny = call a\nz = add x y\nret z\nend").unwrap();
    for (start, direction, first, last) in [
        ("main", "callees", "main::main", "leaf::value"),
        ("leaf::value", "callers", "leaf::value", "main::main"),
    ] {
        let result = cli(
            &[
                "inspect",
                "--root",
                root.to_str().unwrap(),
                "main",
                start,
                "--slice",
                direction,
                "--depth",
                "2",
                "--bytes",
                "2048",
            ],
            true,
        );
        let nodes = result["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| json!([n["function"], n["distance"]]))
            .collect::<Vec<_>>();
        assert_eq!(
            json!(nodes),
            json!([[first, 0], ["left::get", 1], ["right::get", 1], [last, 2]])
        );
        assert_eq!(result["omitted"], 0);
    }
}

#[test]
fn slice_budget_counts_newline_and_preserves_owned_moves() {
    use sha2::{Digest, Sha256};
    let slice = |bytes: usize, success| {
        cli(
            &[
                "inspect",
                "examples/editor.a0",
                "init",
                "--slice",
                "callees",
                "--depth",
                "2",
                "--bytes",
                &bytes.to_string(),
            ],
            success,
        )
    };
    let full = slice(4096, true);
    assert_eq!(
        full["revision"],
        format!(
            "{:x}",
            Sha256::digest(include_bytes!("../examples/editor.a0"))
        )
    );
    assert_eq!(
        full["nodes"][0]["moves"],
        json!([["empty", 10], ["one", 11], ["data", 13], ["s", 14]])
    );
    assert_eq!(full["nodes"][2]["function"], "plus");
    for count in 0..=3 {
        let mut prefix = full.clone();
        prefix["nodes"].as_array_mut().unwrap().truncate(count);
        prefix["omitted"] = json!(3 - count);
        let size = prefix.to_string().len() + 1;
        assert_eq!(slice(size, true), prefix);
        if count == 0 {
            let error = slice(size - 1, false);
            assert_eq!(error["code"], "E_LIMIT");
            assert_eq!(error["minimum_bytes"], size);
        } else {
            assert_eq!(slice(size - 1, true)["omitted"], 4 - count);
        }
    }
}
#[test]
fn project_patch_publishes_only_a_complete_checked_batch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("src");
    fs::create_dir(&root).unwrap();
    let lib = "fn id x:i64 -> i64 # keep\r\nret x\r\nend";
    let main = "import lib id as f\r\nfn main -> i64\r\na = call f 1 # first\r\nb = call f a\r\nret b\r\nend";
    fs::write(root.join("lib"), lib).unwrap();
    fs::write(root.join("main"), main).unwrap();
    let src = root.to_str().unwrap();
    let program = a0c::project(src, "main").unwrap();
    let edits = json!([
        {"module":"main","function":"main","binding":"b","expect":"call f a","replace":"call f a 3"},
        {"module":"lib","function":"id","binding":"@signature","expect":"fn id x:i64 -> i64","replace":"fn id x:i64 y:i64 -> i64"},
        {"module":"main","function":"main","binding":"a","expect":"call f 1","replace":"call f 123 2"}
    ]);
    let batch = json!({"revision":program.revision(),"edits":edits});
    let file = dir.path().join("edit.json");
    let out = dir.path().join("new");
    let apply = |input: &Value, success| {
        fs::write(&file, input.to_string()).unwrap();
        let result = cli(
            &[
                "patch",
                "--root",
                src,
                "main",
                file.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
            ],
            success,
        );
        assert_eq!(fs::read(root.join("lib")).unwrap(), lib.as_bytes());
        assert_eq!(fs::read(root.join("main")).unwrap(), main.as_bytes());
        result
    };
    fs::write(&file, batch.to_string()).unwrap();
    let impact = cli(
        &[
            "patch",
            "--root",
            src,
            "main",
            file.to_str().unwrap(),
            "--preview",
        ],
        true,
    );
    let id = impact["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["function"] == "lib::id")
        .unwrap();
    assert_eq!(id["before"]["params"], json!([["x", "i64"]]));
    assert_eq!(id["after"]["params"], json!([["x", "i64"], ["y", "i64"]]));
    assert_eq!(impact["suite"], "full");
    for (pointer, value, code) in [
        ("/revision", json!("old"), "E_STALE"),
        ("/edits/0/expect", json!("call f 0"), "E_STALE"),
        ("/edits/0/binding", json!("missing"), "E_TARGET"),
        ("/edits/0", edits[2].clone(), "E_EDIT"),
        ("/edits/0/replace", json!("call f a true"), "E_TYPE"),
    ] {
        let mut bad = batch.clone();
        *bad.pointer_mut(pointer).unwrap() = value;
        assert_eq!(apply(&bad, false)["code"], code);
        assert!(!out.exists());
    }
    fs::create_dir(&out).unwrap();
    assert_eq!(apply(&batch, false)["code"], "E_EXISTS");
    fs::remove_dir(&out).unwrap();
    assert_eq!(apply(&batch, true)["ok"], true);
    assert_eq!(
        fs::read_to_string(out.join("lib")).unwrap(),
        lib.replace(" ->", " y:i64 ->")
    );
    assert_eq!(
        fs::read_to_string(out.join("main")).unwrap(),
        main.replace("f 1", "f 123 2").replace("f a", "f a 3")
    );
}

#[test]
fn preview_tracks_candidate_coverage_and_transitive_cost() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("src");
    fs::create_dir(&root).unwrap();
    let source = "fn plus x:i64 y:i64 -> i64
z = add x y
ret z
end
fn count -> i64
a = buf
b = buf
data = push a 1
n = len data
ret n
end
fn wrapper -> i64
x = call count
ret x
end
fn test_one -> bool
v = call wrapper
ok = eq v 1
ret ok
end
fn test_other -> bool
ret true
end";
    fs::write(root.join("main"), source).unwrap();
    let src = root.to_str().unwrap();
    let program = a0c::project(src, "main").unwrap();
    let file = dir.path().join("edit.json");
    let edit = file.to_str().unwrap();
    let preview = |rhs: &str, detach: bool, budget: &str| {
        let mut edits = vec![
            json!({"module":"main","function":"count","binding":"n","expect":"len data","replace":rhs}),
        ];
        if detach {
            edits.push(json!({"module":"main","function":"test_one","binding":"v","expect":"call wrapper","replace":"add 1 0"}));
        }
        fs::write(
            &file,
            json!({"revision":program.revision(),"edits":edits}).to_string(),
        )
        .unwrap();
        cli(
            &[
                "patch",
                "--root",
                src,
                "main",
                edit,
                "--preview",
                "--bytes",
                budget,
            ],
            true,
        )
    };
    let moved = json!({"module":"main","function":"count","binding":"data","expect":"push a 1","replace":"push b 1"});
    fs::write(
        &file,
        json!({"revision":program.revision(),"edits":[moved]}).to_string(),
    )
    .unwrap();
    let impact = cli(&["patch", "--root", src, "main", edit, "--preview"], true);
    let count = impact["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["function"] == "main::count")
        .unwrap();
    assert_eq!(count["before"]["moves"], json!([["a", 8]]));
    assert_eq!(count["after"]["moves"], json!([["b", 8]]));
    let noop = preview("len  data", false, "4096");
    assert_eq!(noop["changes"], json!([]));
    assert_eq!(noop["tests"], json!([]));
    let dynamic = preview("fold data 0 plus", false, "4096");
    assert_eq!(dynamic["suite"], "full");
    let changes = dynamic["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 3);
    for change in changes {
        assert!(change["before"]["max_steps"].is_number());
        assert_eq!(change["after"].get("max_steps"), Some(&Value::Null));
    }
    let rhs = "call plus 1 1";
    assert_eq!(preview(rhs, true, "4096")["suite"], "full");
    let short = preview(rhs, false, "300");
    assert_eq!(short["suite"], "full");
    assert_eq!(short["omitted"], 3);
    let focus = preview(rhs, false, "4096");
    assert_eq!(focus["suite"], "focused");
    let out = dir.path().join("candidate");
    let dst = out.to_str().unwrap();
    cli(&["patch", "--root", src, "main", edit, "-o", dst], true);
    assert_eq!(
        focus["candidate"],
        a0c::project(dst, "main").unwrap().revision()
    );
    let run = cli(&["test", "--root", dst, "main"], false);
    assert_eq!(run["failed"], 1);
    assert_eq!(focus["tests"], json!(["main::test_one"]));
    assert_eq!(run["failures"][0]["function"], "test_one");
}

#[test]
fn host_effects_cross_imports_empty_folds_and_unselected_arms() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("lib"),
        "fn step a:i64 b:i64 -> i64\ns = read_file \"file.read\"\nret a\nend",
    )
    .unwrap();
    fs::write(
        root.join("main"),
        "import lib step as visit
fn reduce -> i64
b = buf
v = fold b 0 visit
ret v
end
fn pure -> i64
ret 1
end
fn left -> i64
v = branch false reduce pure
ret v
end
fn right -> i64
v = branch true pure reduce
ret v
end",
    )
    .unwrap();
    let p = a0c::project(root.to_str().unwrap(), "main").unwrap();
    for name in ["lib::step", "reduce", "left", "right"] {
        assert_eq!(
            p.inspect(name).unwrap()["io"],
            json!(["file.read"]),
            "{name}"
        );
    }
    assert_eq!(p.inspect("pure").unwrap()["io"], json!([]));
}

#[test]
fn missing_grants_preempt_runtime_errors_and_output_creation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entry.a0");
    fs::write(
        &path,
        "fn main -> i64
v = div 1 0
s = read_file \"file.read\"
ret v
end
fn test_first -> bool
ret false
end
fn test_reader -> bool
v = call main
ret true
end
fn pure -> i64
ret 7
end",
    )
    .unwrap();
    let file = path.to_str().unwrap();
    let exe = dir.path().join("denied.exe");
    for args in [
        &["run", file, "main"][..],
        &["trace", file, "main"],
        &["batch", file, "main", "[]"],
        &["test", file],
        &["build", file, "-o", exe.to_str().unwrap()],
    ] {
        let err = cli(args, false);
        assert_eq!(err["code"], "E_CAPABILITY", "{args:?} {err}");
    }
    assert!(!exe.exists());
    assert_eq!(cli(&["run", file, "pure"], true)["value"], 7);
}
