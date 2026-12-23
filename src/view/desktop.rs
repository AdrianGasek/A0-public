use super::*;
use crate::emit::rust_ty;
use std::fmt::Write;

impl Program {
    /// Emit A0 logic and adapters for a validated desktop view.
    pub fn desktop_rust(&self, manifest: &str) -> Result<String> {
        let (layout, _) = self.validated_view(manifest)?;
        let init = entry(self, layout["init"].as_str().unwrap())?;
        let view = entry(self, layout["view"].as_str().unwrap())?;
        let Ty::Record(display) = &view.out else {
            unreachable!("validated projection");
        };
        let planned = self.desktop == Some(Desktop::CheckedSumEdit);
        if planned
            && (init.name != "init"
                || view.name != "view"
                || layout["inputs"] != json!(["selected", "sum", "undo_index"]))
        {
            return Err(invalid(
                "checked replacement requires the declared desktop projection",
            ));
        }

        let mut rust = self.rust();
        writeln!(
            rust,
            "pub type State = {};\npub type Display = {};\npub const INIT: fn() -> Result<State, &'static str> = a0_{};",
            rust_ty(&init.out), rust_ty(&view.out), init.name
        ).unwrap();
        let state_records = match &init.out {
            Ty::Record(name) => Some(&self.records[name]),
            _ => None,
        };
        let inputs = layout["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .zip(&view.params)
            .map(|(input, (_, ty))| {
                let input = input.as_str().unwrap();
                let field = if state_records.is_some() {
                    format!("state.f_{input}")
                } else {
                    "*state".into()
                };
                if *ty == Ty::BorrowedBuf {
                    if state_records.is_some() {
                        format!("&{field}")
                    } else {
                        "state".into()
                    }
                } else {
                    field
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(rust, "pub fn project(state: &State) -> Result<Display, &'static str> {{\nlet display = a0_{}({inputs})?;\nvalidate_layout(state, &display)?;", view.name).unwrap();
        if planned {
            rust.push_str("validate_plan_view(&state.f_data, &display, state.f_selected, state.f_sum, state.f_undo_index)?;\n");
        }
        rust.push_str("Ok(display)\n}\n");

        rust.push_str("fn validate_layout(state: &State, display: &Display) -> Result<(), &'static str> {\nlet _ = (state, display);\n");
        for control in layout["rows"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap())
        {
            match control["kind"].as_str().unwrap() {
                "meter" => {
                    let used = control["used"].as_str().unwrap();
                    let left = control["left"].as_str().unwrap();
                    writeln!(
                        rust,
                        r#"crate::meter_total(display.f_{used}, display.f_{left})?;"#
                    )
                    .unwrap();
                }
                "list" => {
                    let items = control["items"].as_str().unwrap();
                    let selected = control["selected"].as_str().unwrap();
                    let data = if state_records.is_some() {
                        format!("state.f_{items}")
                    } else {
                        "*state".into()
                    };
                    writeln!(rust, r#"crate::selection(&{data}, display.f_{selected})?;"#).unwrap();
                }
                _ => {}
            }
        }
        rust.push_str("Ok(())\n}\n");

        emit_fields(&mut rust, &self.records[display], state_records, &init.out);
        if planned {
            emit_planned(&mut rust, self.optional_undo());
        } else {
            emit_snapshot(&mut rust, state_records, &init.out);
        }

        let mut handlers = String::new();
        rust.push_str("pub const ROWS: &[&[crate::Control]] = &[\n");
        for row in layout["rows"].as_array().unwrap() {
            rust.push_str("&[\n");
            for control in row.as_array().unwrap() {
                emit_control(&mut rust, control);
                if control.get("on").is_some() {
                    self.emit_handler(&mut handlers, control, planned)?;
                }
            }
            rust.push_str("],\n");
        }
        rust.push_str("];\n");
        rust.push_str("pub fn event(state: &mut State, display: &mut Display, _cache: &mut Option<u128>, _replace: crate::Replacement, id: &str, payload: crate::Payload) -> Result<(), &'static str> {\nmatch (id, payload) {\n");
        rust.push_str(&handlers);
        rust.push_str("_ => Err(\"E_ACTION\"),\n}\n}\n");
        Ok(rust)
    }

    fn emit_handler(&self, out: &mut String, control: &Value, planned: bool) -> Result<()> {
        let id = control["id"].as_str().unwrap();
        let binding = control["on"].as_str().unwrap();
        let (name, variant) = binding
            .split_once('.')
            .map_or((binding, None), |(n, v)| (n, Some(v)));
        let (pattern, payload) = match control["kind"].as_str().unwrap() {
            "button" => ("Unit", variant.map(|_| "0i64")),
            "input" if control["payload"] == "text" => ("Text(value)", Some("value")),
            _ => ("Number(value)", Some("value")),
        };
        let action = if let Some(variant) = variant {
            let handler = entry(self, name)?;
            let Ty::Enum(owner) = &handler.params[1].1 else {
                unreachable!("validated action");
            };
            Some(self.enums[owner][variant])
        } else {
            None
        };
        writeln!(out, "({id:?}, crate::Payload::{pattern}) => {{").unwrap();
        if planned {
            if name != "update" || action.is_none() || pattern == "Text(value)" {
                return Err(invalid(
                    "checked replacement events must use the declared enum update",
                ));
            }
            writeln!(
                out,
                "apply_plan(state, display, _cache, _replace, {}i64, {})",
                action.unwrap(),
                payload.unwrap()
            )
            .unwrap();
        } else {
            let mut args = vec!["snapshot(state)?".to_owned()];
            args.extend(action.map(|action| format!("{action}i64")));
            args.extend(payload.map(str::to_owned));
            writeln!(out, "let next = a0_{name}({})?;\nlet shown = project(&next)?;\n*state = next;\n*display = shown;\nOk(())", args.join(", ")).unwrap();
        }
        out.push_str("},\n");
        Ok(())
    }
}

fn emit_fields(
    out: &mut String,
    fields: &BTreeMap<String, Ty>,
    state_fields: Option<&BTreeMap<String, Ty>>,
    state: &Ty,
) {
    out.push_str("pub fn field<'a>(display: &'a Display, name: &str) -> Option<crate::Field<'a>> {\nlet _ = display;\nmatch name {\n");
    for (name, ty) in fields {
        let variant = match ty {
            Ty::Int => "Number",
            Ty::Bool => "Flag",
            Ty::Text => "Text",
            _ => continue,
        };
        let borrow = if *ty == Ty::Text { "&" } else { "" };
        writeln!(
            out,
            "{name:?} => Some(crate::Field::{variant}({borrow}display.f_{name})),"
        )
        .unwrap();
    }
    out.push_str("_ => None,\n}\n}\n");
    out.push_str("pub fn items<'a>(state: &'a State, name: &str) -> &'a [i64] {\n");
    let mut arms = String::new();
    if let Some(fields) = state_fields {
        for (name, ty) in fields {
            if *ty == Ty::Buf {
                writeln!(arms, "{name:?} => &state.f_{name},").unwrap();
            }
        }
    } else if *state == Ty::Buf {
        arms.push_str("\"state\" => state,\n");
    }
    if arms.is_empty() {
        out.push_str("let _ = (state, name);\n&[]\n}\n");
    } else {
        writeln!(out, "match name {{\n{arms}_ => &[],\n}}\n}}").unwrap();
    }
}

fn emit_control(out: &mut String, control: &Value) {
    let field = |key: &str| control[key].as_str().unwrap();
    let optional = |key: &str| control[key].as_str();
    let id = field("id");
    let label = field("label");
    match field("kind") {
        "label" => writeln!(out, "crate::Control::Label {{ id: {id:?}, label: {label:?}, value: {:?} }},", optional("value")),
        "meter" => writeln!(out, "crate::Control::Meter {{ id: {id:?}, label: {label:?}, used: {:?}, left: {:?} }},", field("used"), field("left")),
        "button" => writeln!(out, "crate::Control::Button {{ id: {id:?}, label: {label:?}, enabled: {:?}, shortcut: {:?} }},", optional("enabled"), optional("shortcut")),
        "input" => writeln!(out, "crate::Control::Input {{ id: {id:?}, label: {label:?}, numeric: {} }},", field("payload") == "i64"),
        "list" => writeln!(out, "crate::Control::List {{ id: {id:?}, label: {label:?}, items: {:?}, selected: {:?}, rows: {} }},", field("items"), field("selected"), control["rows"].as_u64().unwrap()),
        _ => unreachable!("validated control"),
    }.unwrap();
}

fn emit_snapshot(out: &mut String, fields: Option<&BTreeMap<String, Ty>>, state: &Ty) {
    fn copy(ty: &Ty, value: &str) -> String {
        match ty {
            Ty::Text => format!("crate::Snapshot::snapshot(&{value})?"),
            Ty::Buf | Ty::TextBuf => format!("crate::Snapshot::snapshot(&{value})?"),
            _ => value.to_owned(),
        }
    }
    out.push_str("fn snapshot(state: &State) -> Result<State, &'static str> {\n");
    if let Some(fields) = fields {
        out.push_str("Ok(State {\n");
        for (name, ty) in fields {
            writeln!(out, "f_{name}: {},", copy(ty, &format!("state.f_{name}"))).unwrap();
        }
        out.push_str("})\n");
    } else {
        writeln!(out, "Ok({})", copy(state, "*state")).unwrap();
    }
    out.push_str("}\n");
}

fn emit_planned(out: &mut String, optional: bool) {
    let (index, present) = if optional {
        ("Option<i64>", "index")
    } else {
        ("i64", "(index != -1).then_some(index)")
    };
    writeln!(
        out,
        "type UndoIndex = {index};\nfn target(index: UndoIndex) -> Option<i64> {{ {present} }}"
    )
    .unwrap();
    out.push_str(r#"
fn validate_plan_view(data: &[i64], display: &Display, selected: i64, sum: i64, undo: UndoIndex) -> Result<(), &'static str> {
    crate::selection(data, selected)?;
    if display.f_selected != selected || display.f_sum != sum
        || display.f_can_undo != target(undo).is_some()
        || target(undo).is_some_and(|index| crate::selection(data, index).is_err())
    {
        return Err("E_RANGE");
    }
    Ok(())
}
fn apply_plan(state: &mut State, display: &mut Display, cache: &mut Option<u128>, replace: crate::Replacement, action: i64, payload: i64) -> Result<(), &'static str> {
    let plan = a0_plan_edit(&state.f_data, state.f_selected, state.f_undo_index, state.f_undo_value, action, payload)?;
    let mut sum = state.f_sum;
    let mut write = None;
    if let Some(index) = target(plan.f_index) {
        let index = usize::try_from(index).map_err(|_| "E_BOUNDS")?;
        let (total, magnitude) = replace(&state.f_data, sum, *cache, index, plan.f_value)?;
        sum = total;
        write = Some((index, magnitude));
    }
    let shown = a0_view(plan.f_selected, sum, plan.f_undo_index)?;
    // Layout validation reads only list lengths, which the plan cannot change.
    validate_layout(state, &shown)?;
    validate_plan_view(&state.f_data, &shown, plan.f_selected, sum, plan.f_undo_index)?;
    if let Some((index, magnitude)) = write {
        state.f_data[index] = plan.f_value;
        *cache = Some(magnitude);
    }
    state.f_selected = plan.f_selected;
    state.f_sum = sum;
    state.f_undo_index = plan.f_undo_index;
    state.f_undo_value = plan.f_undo_value;
    *display = shown;
    Ok(())
}
"#);
}
