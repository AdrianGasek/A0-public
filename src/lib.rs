//! A0: typed, single-assignment program fragments. No arbitrary Rust snippets.
#![forbid(unsafe_code)]
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
mod check;
mod contract;
pub use contract::contract;
mod editor_storage;
mod emit;
pub use editor_storage::EditorStorage;
mod json_codec;
pub use json_codec::{MAX_JSON_BUFFER_ITEMS, MAX_JSON_BYTES, MAX_JSON_DEPTH};
mod loopback_http;
pub use loopback_http::LoopbackHttp;
mod parse;
pub use parse::format_source;
mod patch;
pub use patch::{patch, patch_project, prepare_project};
const MAX_STEPS: usize = 1_000_000;
const MAX_TEXT_BUFFER_ITEMS: usize = 4_096;
const MAX_TEXT_BUFFER_BYTES: usize = 1_048_576;
pub const MAX_SOURCE_BYTES: usize = 1_048_576;
pub type Result<T> = std::result::Result<T, Value>;

fn error(code: &str, line: usize, detail: impl fmt::Display) -> Value {
    json!({"code":code,"line":line,"detail":detail.to_string(),"span":null})
}
type Enums = BTreeMap<String, BTreeMap<String, i64>>;
type Records = BTreeMap<String, BTreeMap<String, Ty>>;
#[derive(Clone, Debug, Eq, PartialEq)]
enum Ty {
    Text,
    Int,
    Bool,
    Optional,
    Outcome,
    Buf,
    TextBuf,
    BorrowedBuf,
    BorrowedTextBuf,
    Record(String),
    Enum(String),
}
impl Ty {
    fn name(&self) -> &str {
        match self {
            Self::Text => "text",
            Self::Int => "i64",
            Self::Optional => "option<i64>",
            Self::Outcome => "result<i64>",
            Self::Bool => "bool",
            Self::Buf => "buf",
            Self::TextBuf => "buf<text>",
            Self::BorrowedBuf => "&buf",
            Self::BorrowedTextBuf => "&buf<text>",
            Self::Enum(name) | Self::Record(name) => name,
        }
    }

    fn borrowed_owner(&self) -> Option<Self> {
        match self {
            Self::BorrowedBuf => Some(Self::Buf),
            Self::BorrowedTextBuf => Some(Self::TextBuf),
            _ => None,
        }
    }
}
// Only pass slices borrowed directly from the source scanner.
fn span(src: &str, line: usize, token: &str) -> Value {
    if token.is_empty() {
        return Value::Null;
    }
    let start = token.as_ptr() as usize - src.as_ptr() as usize;
    let prefix = src[..start].rsplit('\n').next().unwrap();
    json!({"start":start,"end":start+token.len(),"line":line,"column":prefix.chars().count()+1})
}
fn located(src: &str, line: usize, token: &str, mut diagnostic: Value) -> Value {
    diagnostic["span"] = span(src, line, token);
    diagnostic
}
struct Inst<'s> {
    line: usize,
    name: String,
    rhs: Vec<&'s str>,
}
struct Func<'s> {
    declaration: &'s str,
    line: usize,
    name: String,
    params: Vec<(String, Ty)>,
    out: Ty,
    code: Vec<Inst<'s>>,
    ret: (usize, &'s str),
}

// Parsed tokens never reach the code generator. Operand names are resolved
// and literals are normalized before a Program can be constructed.
#[derive(Clone)]
enum Operand {
    Local(String),
    Borrow(String),
    Text(String),
    Int(i64),
    Bool(bool),
    Variant(String, String),
}
#[derive(Clone, Copy)]
enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Min,
    Max,
    Lt,
    Eq,
}
// The checker dispatches only through this inventory. Fixed arity is the
// number of roles. Fields and Arguments denote declaration-dependent tails.
#[derive(Clone, Copy)]
enum Role {
    BorrowText,
    Integer,
    OptionalValue,
    ResultValue,
    Condition,
    BorrowBuffer,
    BorrowTextBuffer,
    MoveBuffer,
    Function,
    RecordType,
    Fields,
    Owner,
    Field,
    EnumValue,
    Arms,
    Arguments,
}
fn fixed_arity(roles: &[Role]) -> Option<usize> {
    (!matches!(roles.last(), Some(Role::Fields | Role::Arguments))).then_some(roles.len())
}
impl Role {
    fn value(self) -> Option<(Ty, bool)> {
        Some(match self {
            Self::OptionalValue => (Ty::Optional, false),
            Self::ResultValue => (Ty::Outcome, false),
            Self::BorrowText => (Ty::Text, false),
            Self::Integer => (Ty::Int, false),
            Self::Condition => (Ty::Bool, false),
            Self::BorrowBuffer => (Ty::Buf, false),
            Self::BorrowTextBuffer => (Ty::TextBuf, false),
            Self::MoveBuffer => (Ty::Buf, true),
            _ => return None,
        })
    }
}
#[derive(Clone, Copy)]
enum Kind {
    Bin(Binary),
    Select,
    Make,
    Read,
    Take,
    Buffer,
    Push,
    Filter,
    TextBuffer,
    TextAppend,
    TextFilter,
    TextGet,
    TextLen,
    ParseDecimal,
    FormatDecimal,
    Scale,
    Concat,
    ReadFile,
    Bytes,
    Scalars,
    Len,
    Get,
    Present,
    Absent,
    IsSome,
    Lookup,
    TryGet,
    UnwrapOr,
    Recover,
    Find,
    Fold,
    Set,
    Call,
    Branch,
    Match,
}
const OPERATIONS: &[(&str, Kind, &[Role])] = {
    use Kind::*;
    use Role::*;
    &[
        ("parse_decimal", ParseDecimal, &[BorrowText, Integer]),
        ("format_decimal", FormatDecimal, &[Integer, Integer]),
        ("scale", Scale, &[Integer, Integer, Integer]),
        ("concat", Concat, &[BorrowText, BorrowText]),
        ("read_file", ReadFile, &[BorrowText]),
        ("bytes", Bytes, &[BorrowText]),
        ("scalars", Scalars, &[BorrowText]),
        ("add", Bin(Binary::Add), &[Integer, Integer]),
        ("sub", Bin(Binary::Sub), &[Integer, Integer]),
        ("mul", Bin(Binary::Mul), &[Integer, Integer]),
        ("div", Bin(Binary::Div), &[Integer, Integer]),
        ("rem", Bin(Binary::Rem), &[Integer, Integer]),
        ("min", Bin(Binary::Min), &[Integer, Integer]),
        ("max", Bin(Binary::Max), &[Integer, Integer]),
        ("lt", Bin(Binary::Lt), &[Integer, Integer]),
        ("eq", Bin(Binary::Eq), &[Integer, Integer]),
        ("select", Select, &[Condition, Integer, Integer]),
        ("make", Make, &[RecordType, Fields]),
        ("read", Read, &[Owner, Field]),
        ("take", Take, &[Owner, Field]),
        ("buf", Buffer, &[]),
        ("push", Push, &[MoveBuffer, Integer]),
        ("filter", Filter, &[BorrowBuffer, Integer]),
        ("text_buf", TextBuffer, &[]),
        ("text_append", TextAppend, &[BorrowTextBuffer, BorrowText]),
        ("text_filter", TextFilter, &[BorrowTextBuffer, BorrowText]),
        ("text_get", TextGet, &[BorrowTextBuffer, Integer]),
        ("text_len", TextLen, &[BorrowTextBuffer]),
        ("len", Len, &[BorrowBuffer]),
        ("some", Present, &[Integer]),
        ("none", Absent, &[]),
        ("is_some", IsSome, &[OptionalValue]),
        ("lookup", Lookup, &[BorrowBuffer, Integer]),
        ("try_get", TryGet, &[BorrowBuffer, Integer]),
        ("unwrap_or", UnwrapOr, &[OptionalValue, Integer]),
        ("recover", Recover, &[ResultValue, Integer]),
        ("get", Get, &[BorrowBuffer, Integer]),
        ("find", Find, &[BorrowBuffer, Function]),
        ("fold", Fold, &[BorrowBuffer, Integer, Function]),
        ("set", Set, &[MoveBuffer, Integer, Integer]),
        ("call", Call, &[Function, Arguments]),
        (
            "branch",
            Branch,
            &[Condition, Function, Function, Arguments],
        ),
        ("match", Match, &[EnumValue, Arms, Arguments]),
    ]
};

#[derive(Clone)]
enum Op {
    Bin(Binary, Operand, Operand),
    Select(Operand, Operand, Operand),
    Make(String, Vec<(String, Operand)>),
    Read(String, String),
    Take(String, String),
    Buffer,
    Push(Operand, Operand),
    Filter(Operand, Operand),
    TextBuffer,
    TextAppend(Operand, Operand),
    TextFilter(Operand, Operand),
    TextGet(Operand, Operand),
    TextLen(Operand),
    ParseDecimal(Operand, Operand),
    FormatDecimal(Operand, Operand),
    Scale(Operand, Operand, Operand),
    Concat(Operand, Operand),
    ReadFile(Operand),
    Bytes(Operand),
    Scalars(Operand),
    Len(Operand),
    Get(Operand, Operand),
    Present(Operand),
    Absent,
    IsSome(Operand),
    Lookup(Operand, Operand),
    TryGet(Operand, Operand),
    UnwrapOr(Operand, Operand),
    Recover(Operand, Operand),
    Find(Operand, String),
    Fold(Operand, Operand, String),
    Set(Operand, Operand, Operand),
    Call(String, Vec<Operand>),
    Match {
        test: Operand,
        arms: Vec<(Operand, String)>,
        args: Vec<Operand>,
    },
    Branch {
        test: Operand,
        yes: String,
        no: String,
        args: Vec<Operand>,
    },
}
#[derive(Clone)]
struct Binding {
    line: usize,
    name: String,
    text: String,
    ty: Ty,
    op: Op,
}
#[derive(Clone, Copy, Eq, PartialEq, Ord, PartialOrd)]
enum Capability {
    FileRead,
}

impl Capability {
    fn name(self) -> &'static str {
        match self {
            Self::FileRead => "file.read",
        }
    }
}

// Only the host can supply grants. No adapters are installed yet.
const HOST_GRANTS: &[Capability] = &[];

#[derive(Clone)]
struct Typed {
    io: BTreeSet<Capability>,
    return_line: usize,
    moves: Vec<(String, usize)>,
    line: usize,
    variants: Vec<(String, String)>,
    name: String,
    params: Vec<(String, Ty)>,
    out: Ty,
    code: Vec<Binding>,
    ret: Operand,
    result_text: String,
    calls: BTreeSet<String>,
    steps: usize,
    dynamic: bool,
    depth: usize,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Desktop {
    Meter,
    List,
    CheckedSumEdit,
}

pub struct Program {
    revision: String,
    callers: Vec<Vec<usize>>,
    enums: Enums,
    desktop: Option<Desktop>,
    records: Records,
    funcs: Vec<Typed>,
    locations: BTreeMap<String, (String, String, Value)>,
}

mod project;
mod slice;
mod view;
pub use project::{ProjectCache, ProjectCacheStats, compile, editor, project};
pub use view::MAX_VIEW_MANIFEST_BYTES;

impl Program {
    pub fn optional_undo(&self) -> bool {
        self.desktop == Some(Desktop::CheckedSumEdit)
            && self.records["state"]["undo_index"] == Ty::Optional
    }

    pub fn desktop(&self) -> Option<Desktop> {
        self.desktop
    }

    fn display_name(&self, symbol: &str) -> String {
        match self.locations.get(symbol) {
            Some((path, name, _)) => format!("{path}::{name}"),
            None => symbol.into(),
        }
    }
    pub fn summary(&self) -> Value {
        let names: Vec<_> = self
            .funcs
            .iter()
            .map(|t| self.display_name(&t.name))
            .collect();
        json!({"ok":true,"functions":names})
    }
    fn resolve(&self, name: &str) -> Result<usize> {
        self.funcs
            .iter()
            .position(|f| {
                (f.name == name && !name.starts_with(|c: char| c.is_ascii_digit()))
                    || self.display_name(&f.name) == name
            })
            .ok_or_else(|| error("E_FN", 0, name))
    }
    pub fn inspect(&self, name: &str) -> Result<Value> {
        let index = self.resolve(name)?;
        let f = &self.funcs[index];
        let callers: Vec<_> = self.callers[index]
            .iter()
            .map(|&i| self.display_name(&self.funcs[i].name))
            .collect();
        let args: Vec<_> = f
            .params
            .iter()
            .map(|(id, ty)| json!([id, ty.name()]))
            .collect();
        let bindings: Vec<_> = f
            .code
            .iter()
            .map(|v| json!([v.name, v.ty.name(), v.text]))
            .collect();
        let mut info = json!({
            "variants":f.variants.iter().map(|(owner,v)|json!({"enum":owner,"variant":v,"code":self.enums[owner][v]})).collect::<Vec<_>>(),"function":name,"params":args,"output":f.out.name(),"bindings":bindings,
            "return":f.result_text,"calls":f.calls.iter().map(|s|self.display_name(s)).collect::<Vec<_>>(),"callers":callers,"io":f.io.iter().map(|c|c.name()).collect::<Vec<_>>(),
            "max_steps":(!f.dynamic).then_some(f.steps),"max_depth":f.depth
        });
        if let Some((path, local, site)) = self.locations.get(&f.name) {
            info["module"] = json!(path);
            info["function"] = json!(local);
            info["span"] = site.clone();
            info["span"]["module"] = json!(path);
        }
        Ok(info)
    }
    pub fn rust(&self) -> String {
        emit::generate(self, None)
    }

    /// Only typed zero-argument predicates are test declarations.
    pub fn tests(&self) -> impl Iterator<Item = (&str, usize)> {
        self.funcs
            .iter()
            .filter(|f| f.name.starts_with("test_") && f.params.is_empty() && f.out == Ty::Bool)
            .map(|f| (f.name.as_str(), f.line))
    }

    pub fn test_executable(&self) -> Result<String> {
        use std::fmt::Write;
        let mut dispatch = String::from("match std::env::args().nth(1).as_deref() {");
        for (index, (name, _)) in self.tests().enumerate() {
            self.entry_function(name)?;
            writeln!(dispatch, r#"Some("{index}") => a0_{name}(),"#).unwrap();
        }
        dispatch.push_str("_ => std::process::exit(2) }");
        Ok(self.entry(&dispatch, r#"println!("{}", value)"#, None))
    }

    /// Build a small native entry point. User input is never pasted verbatim.
    pub fn executable(&self, name: &str, args: &[String]) -> Result<String> {
        self.native_entry(name, args, None)
    }

    pub fn runtime_site(&self, function: usize, instruction: usize) -> Option<Value> {
        let f = self.funcs.get(function)?;
        let (binding, line) = if instruction == f.code.len() {
            ("ret", f.return_line)
        } else {
            let b = f.code.get(instruction)?;
            (b.name.as_str(), b.line)
        };
        Some(json!({"function":self.display_name(&f.name),"binding":binding,"line":line}))
    }

    /// Compile a value-independent entry for a batch of i64 argument vectors.
    pub fn batch_entry(&self, name: &str) -> Result<(String, usize)> {
        let f = self.entry_function(name)?;
        for (id, ty) in &f.params {
            if *ty != Ty::Int {
                return Err(json!({"code":"E_ARG","param":id,"expected":"i64"}));
            }
        }
        let args = vec![r#"args.next().unwrap().parse::<i64>().unwrap()"#; f.params.len()];
        let call = format!(
            "{{ let mut args = std::env::args().skip(1); a0_{}({}) }}",
            f.name,
            args.join(", ")
        );
        Ok((self.render_entry(f, &call, Some(false)), f.params.len()))
    }

    fn entry_function(&self, name: &str) -> Result<&Typed> {
        let f = self
            .funcs
            .iter()
            .find(|t| t.name == name && !name.starts_with(|c: char| c.is_ascii_digit()))
            .ok_or_else(|| error("E_FN", 0, name))?;
        if let Some(cap) = f.io.iter().find(|c| !HOST_GRANTS.contains(c)) {
            return Err(
                json!({"code":"E_CAPABILITY","function":name,"capability":cap.name(),"line":f.line}),
            );
        }
        Ok(f)
    }

    pub fn native_entry(&self, name: &str, args: &[String], trace: Option<bool>) -> Result<String> {
        let f = self.entry_function(name)?;
        if args.len() != f.params.len() {
            return Err(json!({"code":"E_ARITY","expected":f.params.len(),"actual":args.len()}));
        }
        let mut values = Vec::new();
        for (raw, (id, ty)) in args.iter().zip(&f.params) {
            let err = || json!({"code":"E_ARG","param":id,"expected":ty.name()});
            let literal = match ty {
                Ty::Enum(owner) => {
                    let variants = &self.enums[owner];
                    let key = raw
                        .strip_prefix(owner)
                        .and_then(|s| s.strip_prefix('.'))
                        .unwrap_or(raw);
                    let code = variants
                        .get(key)
                        .copied()
                        .or_else(|| {
                            raw.parse()
                                .ok()
                                .filter(|n| variants.values().any(|v| v == n))
                        })
                        .ok_or_else(err)?;
                    format!("{code}i64")
                }
                Ty::Int => format!("{}i64", raw.parse::<i64>().map_err(|_| err())?),
                Ty::Bool => raw.parse::<bool>().map_err(|_| err())?.to_string(),
                _ => {
                    let value = json_codec::read(raw, "JSON").map_err(|_| err())?;
                    self.validate_json(ty, &value, false).map_err(|_| err())?;
                    self.json_literal(ty, &value)
                }
            };
            values.push(literal);
        }
        let call = format!("a0_{}({})", f.name, values.join(", "));

        Ok(self.render_entry(f, &call, trace))
    }

    // Called only after JSON type validation. Format decoded data as Rust literals.
    fn json_literal(&self, ty: &Ty, value: &Value) -> String {
        match ty {
            Ty::Text => format!("String::from({:?})", value.as_str().unwrap()),
            Ty::Optional if value.is_null() => "None".into(),
            Ty::Optional => format!("Some({value}i64)"),
            Ty::Outcome if value == "E_BOUNDS" => "Err(())".into(),
            Ty::Outcome => format!("Ok({value}i64)"),
            Ty::Int | Ty::Enum(_) => format!("{value}i64"),
            Ty::Bool => value.to_string(),
            Ty::Buf | Ty::BorrowedBuf | Ty::TextBuf | Ty::BorrowedTextBuf => {
                let element = if matches!(ty, Ty::Buf | Ty::BorrowedBuf) {
                    Ty::Int
                } else {
                    Ty::Text
                };
                let prefix = if ty.borrowed_owner().is_some() {
                    "&"
                } else {
                    "vec!"
                };
                let items = value
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|item| self.json_literal(&element, item))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{prefix}[{items}]")
            }
            Ty::Record(name) => {
                let parts = self.records[name]
                    .iter()
                    .map(|(field, kind)| {
                        format!("f_{field}: {}", self.json_literal(kind, &value[field]))
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{} {{ {parts} }}", emit::record_name(name))
            }
        }
    }

    fn render_entry(&self, f: &Typed, call: &str, trace: Option<bool>) -> String {
        let print = if matches!(f.out, Ty::Enum(_)) {
            r#"println!("{}", value as i64)"#.into()
        } else if let Ty::Record(name) = &f.out {
            let fields = self.records[name]
                .iter()
                .map(|(field, ty)| {
                    format!(
                        r#"print!("\"{field}\":"); {};"#,
                        print_value(ty, &format!("value.f_{field}"))
                    )
                })
                .collect::<Vec<_>>()
                .join(r#"print!(",");"#);
            format!(r#"{{ print!("{{{{"); {fields} println!("}}}}"); }}"#)
        } else {
            format!("{{ {}; println!(); }}", print_value(&f.out, "value"))
        };
        self.entry(call, &print, trace)
    }

    fn entry(&self, call: &str, print: &str, trace: Option<bool>) -> String {
        let functions = emit::generate(self, trace);
        format!(
            r#"{functions}
fn main() {{
    match {call} {{
        Ok(value) => {print},
        Err(code) => {{
            eprintln!("{{}}", code);
            std::process::exit(2)
        }}
    }}
}}
"#
        )
    }
}

fn print_value(ty: &Ty, expr: &str) -> String {
    match ty {
        Ty::Text => format!(
            r#"{{print!("\""); for c in {expr}.chars() {{ match c {{
            '"' => print!("\\\""), '\\' => print!("\\\\"), '\0'..='\u{{1f}}'=>print!("\\u{{:04x}}",c as u32),
            _=>print!("{{}}",c)
        }} }} print!("\""); }}"#
        ),
        Ty::TextBuf => {
            let print_item = print_value(&Ty::Text, "item");
            format!(
                r#"{{print!("["); for (i, item) in {expr}.iter().enumerate() {{
                    if i != 0 {{ print!(","); }}
                    {print_item}
                }} print!("]"); }}"#
            )
        }
        Ty::Optional => {
            format!(r#"match {expr} {{ Some(n)=>print!("{{}}",n), None=>print!("null") }}"#)
        }
        Ty::Outcome => format!(
            r#"match {expr} {{ Ok(n)=>print!("{{}}",n), Err(())=>print!("\"E_BOUNDS\"") }}"#
        ),
        _ => format!(r#"print!("{{:?}}", {expr})"#),
    }
}

pub use slice::Direction;
