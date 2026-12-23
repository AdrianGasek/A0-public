use super::*;

fn input(kind: Kind, role: Role) -> Value {
    use Role::*;
    match role {
        Integer if matches!(kind, Kind::Bin(Binary::Eq)) => {
            json!({"type":"i64_or_text_or_same_enum","effect":"by_type","text":"borrow"})
        }
        Function if matches!(kind, Kind::Find) => {
            json!({"type":"function","role":"callback","inputs":["i64"],"result":"bool"})
        }
        Function if matches!(kind, Kind::Fold) => {
            json!({"type":"function","role":"callback","inputs":["i64","i64"],"result":"i64"})
        }
        Function => json!({"type":"function"}),
        RecordType => json!({"type":"record_name"}),
        Fields => json!({"type":"field:value","effect":"by_type"}),
        Owner => json!({"type":"record","effect":"borrow"}),
        Field => {
            json!({"type":"field_name","effect":if matches!(kind,Kind::Take) {"move"} else {"copy"}})
        }
        EnumValue => json!({"type":"enum","effect":"copy"}),
        Arms => json!({"type":"variant:function","exhaustive":true,"same_signature":true}),
        Arguments => {
            json!({"type":"parameters","effect":"by_type","borrow":"&buf","borrow_types":["&buf","&buf<text>"]})
        }
        BorrowText | OptionalValue | ResultValue | Integer | Condition | BorrowBuffer
        | BorrowTextBuffer | MoveBuffer => {
            let (ty, take) = role.value().expect("value argument");
            let effect = if take {
                "move"
            } else if matches!(ty, Ty::Buf | Ty::TextBuf | Ty::Text) {
                "borrow"
            } else {
                "copy"
            };
            json!({"type":ty.name(),"effect":effect})
        }
    }
}

fn operation(name: &str, kind: Kind, roles: &[Role]) -> Value {
    use Kind::*;
    let inputs: Vec<_> = roles.iter().map(|&r| input(kind, r)).collect();
    let (ty, effect) = match kind {
        IsSome | Bin(Binary::Lt | Binary::Eq) => ("bool", "copy"),
        ParseDecimal | Scale | Bytes | Scalars | Bin(_) | Select | Len | TextLen | Get | Fold
        | Recover | UnwrapOr => ("i64", "copy"),
        Find | Lookup | Present | Absent => ("option<i64>", "copy"),
        TryGet => ("result<i64>", "copy"),
        ReadFile | FormatDecimal | Concat | TextGet => ("text", "owned"),
        Take => ("owned_field", "owned"),
        Buffer | Push | Set | Filter => ("buf", "owned"),
        TextBuffer | TextAppend | TextFilter => ("buf<text>", "owned"),
        Make => ("record", "owned"),
        Read => ("scalar_field", "copy"),
        Call | Branch | Match => ("callee_result", "by_type"),
    };
    let extra = match kind {
        Find | Fold => "per_item_step_plus_callback",
        Filter | TextAppend | TextFilter => "per_item_step",
        Branch | Match => "selected_callee",
        Call => "callee",
        _ => "none",
    };
    let diagnostics: &[&str] = match kind {
        ReadFile => &["E_CAPABILITY"],
        FormatDecimal => &["E_ARITH", "E_ALLOC"],
        ParseDecimal
        | Scale
        | Bin(Binary::Add | Binary::Sub | Binary::Mul | Binary::Div | Binary::Rem) => &["E_ARITH"],
        Get | Set => &["E_BOUNDS"],
        Concat | TextAppend | TextFilter => &["E_ALLOC", "E_LIMIT"],
        TextGet => &["E_BOUNDS", "E_ALLOC", "E_LIMIT"],
        Push | Filter => &["E_ALLOC"],
        Make => &["E_TYPE_NAME", "E_FIELD"],
        Read | Take => &["E_FIELD", "E_TYPE"],
        Match => &["E_CALLEE", "E_BRANCH", "E_TYPE", "E_UNKNOWN", "E_ARITY"],
        Branch => &["E_CALLEE", "E_BRANCH"],
        Find | Fold => &["E_CALLEE", "E_TYPE"],
        Call => &["E_CALLEE"],
        _ => &[],
    };
    json!({"name":name,"arity":fixed_arity(roles),"inputs":inputs,
        "result":{"type":ty,"effect":effect},"cost":{"steps":1,"extra":extra},"diagnostics":diagnostics})
}

pub fn contract(filter: Option<&str>) -> Result<Value> {
    let operations: Vec<_> = OPERATIONS
        .iter()
        .filter(|entry| filter.is_none_or(|name| name == entry.0))
        .map(|&(name, kind, roles)| operation(name, kind, roles))
        .collect();
    if let Some(name) = filter
        && operations.is_empty()
    {
        return Err(error("E_OP", 0, name));
    }
    Ok(
        json!({"schema":1,"version":env!("CARGO_PKG_VERSION"),"features":["buffers","fold","find","records","desktop","borrowed_buffers","enums","match","alternatives","text"],
        "types":["i64","bool","buf","record","&buf","enum","option<i64>","result<i64>","text","buf<text>","&buf<text>"],"max_text_bytes":MAX_SOURCE_BYTES,"max_text_buffer_items":MAX_TEXT_BUFFER_ITEMS,"max_text_buffer_bytes":MAX_TEXT_BUFFER_BYTES,"max_steps":MAX_STEPS,"operations":operations}),
    )
}
