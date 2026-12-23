use super::*;
use serde_json::Map;
mod desktop;

/// Maximum UTF-8 size of a view manifest.
pub const MAX_VIEW_MANIFEST_BYTES: usize = 16_384;
const MAX_ROWS: usize = 16;
const MAX_CONTROLS_PER_ROW: usize = 4;
const MAX_LIST_ROWS: u64 = 128;
const MAX_VISIBLE_LIST_ROWS: u64 = 256;

type Object = Map<String, Value>;

fn invalid(detail: impl fmt::Display) -> Value {
    error("E_VIEW", 0, detail)
}

fn object(value: &Value) -> Result<&Object> {
    value.as_object().ok_or_else(|| invalid("expected object"))
}

fn fields(object: &Object, allowed: &[&str]) -> Result<()> {
    if let Some(key) = object.keys().find(|key| !allowed.contains(&key.as_str())) {
        return Err(invalid(format!("unsupported field {key}")));
    }
    Ok(())
}

fn string<'a>(object: &'a Object, key: &str) -> Result<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| invalid(format!("expected string {key}")))
}

fn array<'a>(object: &'a Object, key: &str) -> Result<&'a [Value]> {
    object
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| invalid(format!("expected array {key}")))
}

struct Validator<'a> {
    program: &'a Program,
    state: &'a Ty,
    display: &'a BTreeMap<String, Ty>,
    ids: BTreeSet<String>,
    shortcuts: BTreeSet<String>,
    visible_list_rows: u64,
}

fn entry<'a>(program: &'a Program, name: &str) -> Result<&'a Typed> {
    parse::id(name, 0).map_err(|_| invalid("expected entry function name"))?;
    let function = &program.funcs[program
        .resolve(name)
        .map_err(|_| invalid(format!("unknown function {name}")))?];
    if !function.io.is_empty() {
        return Err(invalid(format!("{name} requires a host capability")));
    }
    Ok(function)
}

fn state_field<'a>(program: &'a Program, state: &'a Ty, name: &str) -> Result<&'a Ty> {
    match state {
        Ty::Record(record) => program.records[record]
            .get(name)
            .ok_or_else(|| invalid(format!("unknown state field {name}"))),
        _ if name == "state" => Ok(state),
        _ => Err(invalid(format!("unknown state field {name}"))),
    }
}

impl Validator<'_> {
    fn display_field(&self, name: &str, allowed: &[Ty]) -> Result<()> {
        if self
            .display
            .get(name)
            .is_some_and(|ty| allowed.contains(ty))
        {
            return Ok(());
        }
        Err(invalid(format!("invalid display binding {name}")))
    }

    fn event(&self, binding: &str, payload: Option<Ty>) -> Result<()> {
        let (name, variant) = binding
            .split_once('.')
            .map_or((binding, None), |(name, variant)| (name, Some(variant)));
        let handler = entry(self.program, name)?;
        let mut params = handler.params.iter().map(|(_, ty)| ty);
        if &handler.out != self.state || params.next() != Some(self.state) {
            return Err(invalid(format!("invalid state signature for {binding}")));
        }
        let expected = if let Some(variant) = variant {
            let Some(Ty::Enum(owner)) = params.next() else {
                return Err(invalid(format!("{name} needs an action enum")));
            };
            if !self.program.enums[owner].contains_key(variant) {
                return Err(invalid(format!("unknown action {binding}")));
            }
            // Legacy enum actions keep their i64 zero payload for buttons.
            Some(payload.unwrap_or(Ty::Int))
        } else {
            payload
        };
        if params.eq(expected.as_ref()) {
            Ok(())
        } else {
            Err(invalid(format!("invalid event payload for {binding}")))
        }
    }

    fn control(&mut self, value: &Value) -> Result<()> {
        let control = object(value)?;
        let id = string(control, "id")?;
        if parse::id(id, 0).is_err() || !self.ids.insert(id.into()) {
            return Err(invalid(format!("invalid or duplicate control ID {id}")));
        }
        let label = string(control, "label")?;
        if label.is_empty() || label.len() > 96 || label.chars().any(char::is_control) {
            return Err(invalid(format!("invalid label for {id}")));
        }
        match string(control, "kind")? {
            "label" => {
                fields(control, &["id", "kind", "label", "value"])?;
                if control.contains_key("value") {
                    self.display_field(string(control, "value")?, &[Ty::Int, Ty::Bool, Ty::Text])?;
                }
            }
            "meter" => {
                fields(control, &["id", "kind", "label", "used", "left"])?;
                self.display_field(string(control, "used")?, &[Ty::Int])?;
                self.display_field(string(control, "left")?, &[Ty::Int])?;
            }
            "button" => {
                fields(
                    control,
                    &["id", "kind", "label", "on", "enabled", "shortcut"],
                )?;
                self.event(string(control, "on")?, None)?;
                if control.contains_key("enabled") {
                    self.display_field(string(control, "enabled")?, &[Ty::Bool])?;
                }
                if control.contains_key("shortcut") {
                    let key = string(control, "shortcut")?;
                    if !matches!(key, "left" | "right" | "r") || !self.shortcuts.insert(key.into())
                    {
                        return Err(invalid(format!("invalid or duplicate shortcut {key}")));
                    }
                }
            }
            "input" => {
                fields(control, &["id", "kind", "label", "on", "payload"])?;
                let payload = match string(control, "payload")? {
                    "i64" => Ty::Int,
                    "text" => Ty::Text,
                    _ => return Err(invalid(format!("unsupported input payload for {id}"))),
                };
                self.event(string(control, "on")?, Some(payload))?;
            }
            "list" => {
                fields(
                    control,
                    &["id", "kind", "label", "on", "items", "selected", "rows"],
                )?;
                if *state_field(self.program, self.state, string(control, "items")?)? != Ty::Buf {
                    return Err(invalid(format!("expected integer buffer for {id}")));
                }
                self.display_field(string(control, "selected")?, &[Ty::Int])?;
                let rows = control["rows"]
                    .as_u64()
                    .filter(|&n| (1..=MAX_LIST_ROWS).contains(&n))
                    .ok_or_else(|| invalid(format!("invalid visible row limit for {id}")))?;
                self.visible_list_rows += rows;
                if self.visible_list_rows > MAX_VISIBLE_LIST_ROWS {
                    return Err(invalid("total visible list row limit exceeded"));
                }
                self.event(string(control, "on")?, Some(Ty::Int))?;
            }
            kind => return Err(invalid(format!("unsupported control {kind}"))),
        }
        Ok(())
    }
}

impl Program {
    /// Validate a declarative view against checked function and record types.
    pub fn check_view(&self, manifest: &str) -> Result<Value> {
        Ok(self.validated_view(manifest)?.1)
    }

    fn validated_view(&self, manifest: &str) -> Result<(Value, Value)> {
        if manifest.len() > MAX_VIEW_MANIFEST_BYTES {
            return Err(invalid("view manifest exceeds 16384 UTF-8 bytes"));
        }
        let value = json_codec::read(manifest, "manifest")
            .map_err(|e| invalid(e["detail"].as_str().unwrap()))?;
        let layout = object(&value)?;
        fields(layout, &["schema", "init", "view", "inputs", "rows"])?;
        if layout.get("schema").and_then(Value::as_u64) != Some(1) {
            return Err(invalid("expected view schema 1"));
        }
        let init = entry(self, string(layout, "init")?)?;
        if !init.params.is_empty() {
            return Err(invalid("init must take no arguments"));
        }
        let view = entry(self, string(layout, "view")?)?;
        let Ty::Record(display) = &view.out else {
            return Err(invalid("view must return a display record"));
        };
        let inputs = array(layout, "inputs")?;
        if inputs.len() != view.params.len() {
            return Err(invalid("view input count differs from its signature"));
        }
        for (input, (_, param)) in inputs.iter().zip(&view.params) {
            let name = input
                .as_str()
                .ok_or_else(|| invalid("expected view input name"))?;
            let ty = state_field(self, &init.out, name)?;
            let compatible = match ty {
                Ty::Int | Ty::Bool | Ty::Optional | Ty::Outcome | Ty::Enum(_) => ty == param,
                Ty::Buf => *param == Ty::BorrowedBuf,
                _ => false,
            };
            if !compatible {
                return Err(invalid(format!("invalid read-only view input {name}")));
            }
        }
        let mut validator = Validator {
            program: self,
            state: &init.out,
            display: &self.records[display],
            ids: BTreeSet::new(),
            shortcuts: BTreeSet::new(),
            visible_list_rows: 0,
        };
        let rows = array(layout, "rows")?;
        if rows.is_empty() || rows.len() > MAX_ROWS {
            return Err(invalid("invalid number of layout rows"));
        }
        for row in rows {
            let controls = row
                .as_array()
                .filter(|row| (1..=MAX_CONTROLS_PER_ROW).contains(&row.len()))
                .ok_or_else(|| invalid("invalid controls in layout row"))?;
            for control in controls {
                validator.control(control)?;
            }
        }
        let summary = json!({"ok":true,"schema":1,"controls":validator.ids.len(),
            "visible_list_rows":validator.visible_list_rows});
        Ok((value, summary))
    }
}
