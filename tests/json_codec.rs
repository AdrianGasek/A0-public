use a0c::{MAX_JSON_BUFFER_ITEMS, MAX_JSON_BYTES, MAX_JSON_DEPTH, compile};
use serde_json::{Value, json};

const SOURCE: &str =
    "record packet name:text amount:i64 values:buf labels:buf<text> last:option<i64>
fn main input:packet -> packet
  ret input
end";

#[test]
fn json_codec_round_trips_records_and_exact_integers() {
    let program = compile(SOURCE).unwrap();
    let raw = r#"{"name":"a:b","amount":9223372036854775807,"values":[-9223372036854775808,0],"labels":["\u0000","😀"],"last":null}"#;
    let value = program.decode_json("packet", raw).unwrap();
    assert_eq!(
        value,
        json!({"name":"a:b","amount":i64::MAX,"values":[i64::MIN,0],"labels":["\0","😀"],"last":null})
    );
    let encoded = program.encode_json("packet", &value).unwrap();
    assert!(encoded.contains("\"amount\":9223372036854775807"));
    assert!(encoded.contains("\"last\":null"));
    assert_eq!(program.decode_json("packet", &encoded).unwrap(), value);
    assert_eq!(
        program.encode_json("option<i64>", &Value::Null).unwrap(),
        "null"
    );
    assert_eq!(program.decode_json("option<i64>", "0").unwrap(), 0);
    assert_eq!(
        program.decode_json("result<i64>", r#""E_BOUNDS""#).unwrap(),
        "E_BOUNDS"
    );
}

#[test]
fn json_codec_matches_cli_types_and_rejects_ambiguous_objects() {
    let program = compile(SOURCE).unwrap();
    let plain = r#"{"amount":7,"labels":[],"last":null,"name":"a:b","values":[]}"#;
    let repeated = plain.replace(r#""name":"a:b""#, r#""name":"a:b","n\u0061me":"other""#);
    let error = program.decode_json("packet", &repeated).unwrap_err();
    assert_eq!(error["code"], "E_JSON");
    assert!(
        error["detail"]
            .as_str()
            .unwrap()
            .contains("duplicate JSON member name")
    );
    assert_eq!(
        program.executable("main", &[repeated]).unwrap_err()["code"],
        "E_ARG"
    );
    for invalid in [
        plain.replace(r#""last":null,"#, ""),
        plain.replace(r#""last":null"#, r#""other":null"#),
        plain.replace(r#""last":null"#, r#""last":false"#),
        plain.replace(r#""amount":7"#, r#""amount":9223372036854775808"#),
    ] {
        assert_eq!(
            program.decode_json("packet", &invalid).unwrap_err()["code"],
            "E_TYPE"
        );
        assert_eq!(
            program.executable("main", &[invalid]).unwrap_err()["code"],
            "E_ARG"
        );
    }
}

#[test]
fn json_codec_distinguishes_numeric_range_from_invalid_syntax() {
    let program = compile(SOURCE).unwrap();
    let raw = |amount: &str| {
        format!(r#"{{"amount":{amount},"labels":[],"last":null,"name":"a:b","values":[]}}"#)
    };
    for amount in ["1e309", "-1e309", &"9".repeat(309)] {
        let input = raw(amount);
        assert_eq!(
            program.decode_json("packet", &input).unwrap_err()["code"],
            "E_TYPE"
        );
        assert_eq!(
            program.executable("main", &[input]).unwrap_err()["code"],
            "E_ARG"
        );
    }
    for input in [
        raw("1e309e"),
        raw("1e309").replace(r#""name":"a:b""#, r#""name":"a:b","n\u0061me":"other""#),
        raw("1e309").replace(r#""name":"a:b""#, r#""name":"\ud800""#),
    ] {
        assert_eq!(
            program.decode_json("packet", &input).unwrap_err()["code"],
            "E_JSON"
        );
    }
    assert_eq!(program.decode_json("i64", "-0").unwrap(), 0);
}

#[test]
fn json_codec_bounds_input_depth_and_collection_size() {
    let program = compile(SOURCE).unwrap();
    let nested = |n: usize| format!("{}0{}", r#"{"x":"#.repeat(n), "}".repeat(n));
    assert_eq!(
        program
            .decode_json("i64", &nested(MAX_JSON_DEPTH))
            .unwrap_err()["code"],
        "E_TYPE"
    );
    assert_eq!(
        program
            .decode_json("i64", &nested(MAX_JSON_DEPTH + 1))
            .unwrap_err()["code"],
        "E_LIMIT"
    );
    assert_eq!(
        program.decode_json("i64", &nested(2_000)).unwrap_err()["code"],
        "E_LIMIT"
    );
    let full = json!(vec![""; 4_096]).to_string();
    assert_eq!(
        program
            .decode_json("buf<text>", &full)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        4_096
    );
    let over = json!(vec![""; 4_097]).to_string();
    assert_eq!(
        program.decode_json("buf<text>", &over).unwrap_err()["code"],
        "E_LIMIT"
    );
}

#[test]
fn json_codec_enforces_the_integer_buffer_limit_in_both_directions() {
    let program = compile(SOURCE).unwrap();
    let mut buffer = vec![Value::from(0); MAX_JSON_BUFFER_ITEMS];
    buffer[0] = Value::from(i64::MIN);
    buffer[MAX_JSON_BUFFER_ITEMS - 1] = Value::from(i64::MAX);
    let mut full = Value::Array(buffer);
    let mut encoded = program.encode_json("buf", &full).unwrap();
    assert_eq!(program.decode_json("buf", &encoded).unwrap(), full);

    encoded.pop();
    encoded.push_str(",0]");
    assert!(encoded.len() < MAX_JSON_BYTES);
    assert_eq!(
        program.decode_json("buf", &encoded).unwrap_err()["code"],
        "E_LIMIT"
    );
    full.as_array_mut().unwrap().push(Value::from(0));
    assert_eq!(
        program.encode_json("buf", &full).unwrap_err()["code"],
        "E_LIMIT"
    );
}

#[test]
fn json_codec_enforces_byte_limits_when_reading_and_writing() {
    let program = compile(SOURCE).unwrap();
    let mut limit = " ".repeat(MAX_JSON_BYTES - 1);
    limit.push('0');
    assert_eq!(program.decode_json("i64", &limit).unwrap(), 0);
    limit.push(' ');
    assert_eq!(
        program.decode_json("i64", &limit).unwrap_err()["code"],
        "E_LIMIT"
    );
    let wide = compile("record pair left:text right:text\nfn main -> i64\n ret 0\nend").unwrap();
    let text = "\0".repeat(800_000);
    let value = json!({"left":text,"right":text});
    assert_eq!(
        wide.encode_json("pair", &value).unwrap_err()["code"],
        "E_LIMIT"
    );
}
