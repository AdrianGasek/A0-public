use super::*;
use std::fmt::Write;

// A0 identifiers are lowercase, so uppercase U encodes underscores unambiguously.
pub(super) fn record_name(name: &str) -> String {
    format!("Record{}", name.replace('_', "U"))
}

fn enum_name(name: &str) -> String {
    format!("Enum{}", name.replace('_', "U"))
}
fn variant_name(name: &str) -> String {
    format!("V{}", name.replace('_', "U"))
}
pub(crate) fn rust_ty(ty: &Ty) -> String {
    match ty {
        Ty::Optional => "Option<i64>".into(),
        Ty::Outcome => "Result<i64,()>".into(),
        Ty::Int => "i64".into(),
        Ty::Text => "String".into(),
        Ty::Bool => "bool".into(),
        Ty::Buf => "Vec<i64>".into(),
        Ty::TextBuf => "Vec<String>".into(),
        Ty::BorrowedBuf => "&[i64]".into(),
        Ty::BorrowedTextBuf => "&[String]".into(),
        Ty::Enum(name) => enum_name(name),
        Ty::Record(name) => record_name(name),
    }
}
impl fmt::Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Variant(owner, key) => write!(f, "{}::{}", enum_name(owner), variant_name(key)),
            Self::Borrow(id) => write!(f, "&v_{id}"),
            Self::Local(id) => write!(f, "v_{id}"),
            Self::Int(i) => write!(f, "{i}i64"),
            Self::Text(t) => write!(f, "String::from({t:?})"),
            Self::Bool(b) => write!(f, "{b}"),
        }
    }
}
fn text_slice(operand: &Operand) -> String {
    match operand {
        Operand::Text(text) => format!("{text:?}"),
        _ => format!("{operand}.as_str()"),
    }
}

fn call(name: &str, args: &[Operand], metered: bool) -> String {
    let values = args
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    if metered {
        format!("inner_{name}(budget, {values})?")
    } else {
        format!("a0_{name}({values})?")
    }
}
fn expr(op: &Op, metered: bool) -> String {
    match op {
        Op::Bin(kind, x, y) => {
            let target = match x {
                Operand::Int(i) if *i < 0 => format!("({x})"),
                _ => x.to_string(),
            };
            let method = match kind {
                Binary::Lt => return format!("{x} < {y}"),
                Binary::Eq => return format!("{x} == {y}"),
                Binary::Min => return format!("{target}.min({y})"),
                Binary::Max => return format!("{target}.max({y})"),
                Binary::Add => "checked_add",
                Binary::Sub => "checked_sub",
                Binary::Mul => "checked_mul",
                Binary::Div => "checked_div",
                Binary::Rem => "checked_rem",
            };
            format!(r#"{target}.{method}({y}).ok_or("E_ARITH")?"#)
        }
        Op::Select(c, x, y) => format!("if {c} {{ {x} }} else {{ {y} }}"),
        Op::Make(name, values) => {
            let fields = values
                .iter()
                .map(|(field, value)| format!("f_{field}: {value}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} {{ {fields} }}", record_name(name))
        }
        Op::Read(owner, field) | Op::Take(owner, field) => format!("v_{owner}.f_{field}"),
        Op::Buffer => "Vec::<i64>::new()".into(),
        Op::Push(data, item) => format!(
            r#"{{ let mut buf = {data}; buf.try_reserve(1).map_err(|_| "E_ALLOC")?; buf.push({item}); buf }}"#
        ),
        Op::Filter(data, target) => format!(
            r#"{{
let mut out = Vec::new();
let target = {target};
for &item in {data}.iter() {{
    charge(budget)?;
    if item == target {{
        out.try_reserve(1).map_err(|_| "E_ALLOC")?;
        out.push(item);
    }}
}}
out
}}"#
        ),
        Op::TextBuffer => "Vec::<String>::new()".into(),
        Op::TextAppend(data, item) => format!(
            r#"{{
let (data, item) = (&{data}, {item});
if data.len() >= {MAX_TEXT_BUFFER_ITEMS} {{ return Err("E_LIMIT"); }}
let mut out = Vec::new();
let mut remaining = {MAX_TEXT_BUFFER_BYTES}usize.checked_sub(item.len()).ok_or("E_LIMIT")?;
for existing in data.iter() {{
    charge(budget)?;
    remaining = remaining.checked_sub(existing.len()).ok_or("E_LIMIT")?;
    push_text(&mut out, existing)?;
}}
push_text(&mut out, item)?;
out
}}"#,
            item = text_slice(item)
        ),
        Op::TextFilter(data, target) => format!(
            r#"{{
let target = {target};
let mut out = Vec::new();
let mut remaining = {MAX_TEXT_BUFFER_BYTES}usize;
for item in {data}.iter() {{
    charge(budget)?;
    if item.as_str() == target {{
        if out.len() == {MAX_TEXT_BUFFER_ITEMS} {{ return Err("E_LIMIT"); }}
        remaining = remaining.checked_sub(item.len()).ok_or("E_LIMIT")?;
        push_text(&mut out, item)?;
    }}
}}
out
}}"#,
            target = text_slice(target)
        ),
        Op::TextGet(data, index) => format!(
            r#"{{
let item = {data}.get(usize::try_from({index}).map_err(|_| "E_BOUNDS")?).ok_or("E_BOUNDS")?;
if item.len() > {MAX_SOURCE_BYTES} {{ return Err("E_LIMIT"); }}
copy_text(item)?
}}"#
        ),
        Op::TextLen(data) => format!("{data}.len() as i64"),
        Op::ReadFile(path) => format!(r#"{{ let _ = &{path}; return Err("E_CAPABILITY") }}"#),
        Op::Bytes(data) => format!("{data}.len() as i64"),
        Op::Scalars(data) => format!("{data}.chars().count() as i64"),
        Op::ParseDecimal(text, places) => format!(
            r#"{{
let (input, places) = (&{text}, {places});
let digits = input.strip_prefix(['+', '-']).unwrap_or(input.as_str());
let (whole, fraction) = match digits.split_once('.') {{
    Some((_, "")) => return Err("E_ARITH"),
    Some(parts) => parts,
    None => (digits, ""),
}};
if !(0..=18).contains(&places) || whole.is_empty() || fraction.len() > places as usize ||
    !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) {{
    return Err("E_ARITH");
}}
let mut value = 0i64;
for byte in whole.bytes().chain(fraction.bytes()) {{
    let digit = i64::from(byte - b'0');
    value = value.checked_mul(10).and_then(|v| v.checked_sub(digit)).ok_or("E_ARITH")?;
}}
value = value.checked_mul(10i64.pow(places as u32 - fraction.len() as u32)).ok_or("E_ARITH")?;
if input.starts_with('-') {{ value }} else {{ value.checked_neg().ok_or("E_ARITH")? }}
}}"#
        ),
        Op::FormatDecimal(value, places) => format!(
            r#"{{
use std::fmt::Write as _;
let (value, places) = ({value}, {places});
if !(0..=18).contains(&places) {{ return Err("E_ARITH"); }}
let mut out = String::new();
out.try_reserve_exact(21).map_err(|_| "E_ALLOC")?;
if value < 0 {{ out.push('-'); }}
let magnitude = value.unsigned_abs();
let unit = 10u64.pow(places as u32);
write!(out, "{{}}", magnitude / unit).map_err(|_| "E_ALLOC")?;
if places > 0 {{
    write!(out, ".{{:0width$}}", magnitude % unit, width = places as usize).map_err(|_| "E_ALLOC")?;
}}
out
}}"#
        ),
        // The product fits i128 and cannot be i128::MIN. The remainder is smaller
        // in magnitude than an i64 divisor, so doubling it also fits.
        Op::Scale(value, numerator, denominator) => format!(
            r#"{{
let product = i128::from({value}) * i128::from({numerator});
let divisor = i128::from({denominator});
let quotient = product.checked_div(divisor).ok_or("E_ARITH")?;
let rounded = if (product % divisor).abs() * 2 >= divisor.abs() {{
    quotient + product.signum() * divisor.signum()
}} else {{ quotient }};
i64::try_from(rounded).map_err(|_| "E_ARITH")?
}}"#
        ),
        Op::Concat(x, y) => format!(
            r#"{{
let (a,b)=(&{x},&{y});
let len=a.len().checked_add(b.len()).filter(|&n|n<={MAX_SOURCE_BYTES}).ok_or("E_LIMIT")?;
let mut s=String::new();
s.try_reserve_exact(len).map_err(|_|"E_ALLOC")?;
s.push_str(a);
s.push_str(b);
s
}}"#
        ),
        Op::Len(data) => format!("{data}.len() as i64"),
        Op::Present(x) => format!("Some({x})"),
        Op::Absent => "None::<i64>".into(),
        Op::IsSome(x) => format!("{x}.is_some()"),
        Op::Lookup(data, index) | Op::TryGet(data, index) => {
            let lookup =
                format!("usize::try_from({index}).ok().and_then(|i| {data}.get(i)).copied()");
            if matches!(op, Op::TryGet(..)) {
                format!("{lookup}.ok_or(())")
            } else {
                lookup
            }
        }
        Op::UnwrapOr(item, fallback) | Op::Recover(item, fallback) => {
            format!("{item}.unwrap_or({fallback})")
        }
        Op::Get(data, index) => format!(
            r#"*{data}.get(usize::try_from({index}).map_err(|_| "E_BOUNDS")?).ok_or("E_BOUNDS")?"#
        ),
        Op::Set(data, index, item) => format!(
            r#"{{ let mut buf = {data}; *buf.get_mut(usize::try_from({index}).map_err(|_| "E_BOUNDS")?).ok_or("E_BOUNDS")? = {item}; buf }}"#
        ),
        Op::Find(data, predicate) => format!(
            "{{ let mut found = None; for &item in {data}.iter() {{ charge(budget)?; if inner_{predicate}(budget, item)? {{ found = Some(item); break; }} }} found }}"
        ),
        Op::Fold(data, seed, step) => format!(
            "{{ let mut acc = {seed}; for &item in {data}.iter() {{ charge(budget)?; acc = inner_{step}(budget, acc, item)?; }} acc }}"
        ),
        Op::Call(name, args) => call(name, args, metered),
        Op::Match { test, arms, args } => {
            let cases = arms
                .iter()
                .map(|(pattern, name)| format!("{pattern} => {},", call(name, args, metered)))
                .collect::<String>();
            format!("match {test} {{ {cases} }}")
        }
        Op::Branch {
            test,
            yes,
            no,
            args,
        } => format!(
            "if {test} {{ {} }} else {{ {} }}",
            call(yes, args, metered),
            call(no, args, metered)
        ),
    }
}
pub(super) fn generate(p: &Program, trace: Option<bool>) -> String {
    let mut output = String::new();
    let ops = || p.funcs.iter().flat_map(|f| f.code.iter().map(|b| &b.op));
    let pushes_text = ops().any(|op| matches!(op, Op::TextAppend(..) | Op::TextFilter(..)));
    if pushes_text || ops().any(|op| matches!(op, Op::TextGet(..))) {
        output.push_str(
            r#"#[allow(dead_code)]
fn copy_text(input: &str) -> Result<String, &'static str> {
    let mut out = String::new();
    out.try_reserve_exact(input.len()).map_err(|_| "E_ALLOC")?;
    out.push_str(input);
    Ok(out)
}
"#,
        );
    }
    if pushes_text {
        output.push_str(
            r#"#[allow(dead_code)]
fn push_text(out: &mut Vec<String>, input: &str) -> Result<(), &'static str> {
    out.try_reserve(1).map_err(|_| "E_ALLOC")?;
    out.push(copy_text(input)?);
    Ok(())
}
"#,
        );
    }
    for (owner, variants) in &p.enums {
        let name = enum_name(owner);
        writeln!(
            output,
            "#[derive(Clone,Copy,PartialEq)]\n#[repr(i64)]\npub enum {name} {{"
        )
        .unwrap();
        for (key, code) in variants {
            writeln!(output, "{} = {code},", variant_name(key)).unwrap();
        }
        writeln!(output,"}}\nimpl {name} {{ pub fn from_code(code:i64)->Result<Self,&'static str>{{ match code {{").unwrap();
        for (key, code) in variants {
            writeln!(output, "{code} => Ok(Self::{}),", variant_name(key)).unwrap();
        }
        output.push_str("_ => Err(\"E_ACTION\"), } } }\n");
    }
    for (name, fields) in &p.records {
        writeln!(output, "pub struct {} {{", record_name(name)).unwrap();
        for (field, ty) in fields {
            writeln!(output, "    pub f_{field}: {},", rust_ty(ty)).unwrap();
        }
        output.push_str("}\n");
    }
    let metered = p.funcs.iter().any(|f| f.dynamic);
    let wrapped = metered || !p.enums.is_empty();
    if metered {
        output.push_str(
            r#"fn charge(budget: &mut usize) -> Result<(), &'static str> {
    *budget = budget.checked_sub(1).ok_or("E_LIMIT")?;
    Ok(())
}
"#,
        );
    }
    if let Some(enabled) = trace {
        writeln!(output, "const TRACE:bool={enabled};").unwrap();
        output.push_str(
            r#"
// On an early return each active frame reports its last attempted instruction.
struct Frame(usize, usize);
impl Frame {
    fn visit(&mut self, index:usize) {
        self.1=index;
        if TRACE {
            use std::sync::atomic::{AtomicUsize,Ordering};
            static COUNT:AtomicUsize=AtomicUsize::new(0);
            match COUNT.fetch_add(1,Ordering::Relaxed) {
                0..64 => eprintln!("event {} {}",self.0,index),
                64 => eprintln!("truncated"),
                _ => {}
            }
        }
    }
}
impl Drop for Frame {
    fn drop(&mut self) { eprintln!("frame {} {}",self.0,self.1); }
}
"#,
        );
    }
    for (function, f) in p.funcs.iter().enumerate() {
        let params = |external: bool| {
            f.params
                .iter()
                .map(|(name, t)| {
                    format!(
                        "v_{name}: {}",
                        if external && matches!(t, Ty::Enum(_)) {
                            "i64".into()
                        } else {
                            rust_ty(t)
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let external = params(true);
        output.push_str("#[allow(unused_variables, dead_code)]\n");
        writeln!(
            output,
            "pub fn a0_{}({external}) -> Result<{}, &'static str> {{",
            f.name,
            rust_ty(&f.out)
        )
        .unwrap();
        // Library exports must enforce denial even without a CLI entry.
        if f.io.iter().any(|cap| !HOST_GRANTS.contains(cap)) {
            output.push_str("    Err(\"E_CAPABILITY\")\n}\n");
            continue;
        }
        if wrapped {
            let params = params(false);
            let args = f
                .params
                .iter()
                .map(|(name, t)| {
                    if let Ty::Enum(owner) = t {
                        format!("{}::from_code(v_{name})?", enum_name(owner))
                    } else {
                        format!("v_{name}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(
                output,
                "    inner_{}(&mut {MAX_STEPS}usize, {args})\n}}",
                f.name
            )
            .unwrap();
            writeln!(output, "#[allow(unused_variables, dead_code)]\nfn inner_{}(budget: &mut usize, {params}) -> Result<{}, &'static str> {{", f.name, rust_ty(&f.out)).unwrap();
        }
        if trace.is_some() {
            writeln!(output, "    let mut frame = Frame({function},0);").unwrap();
        }
        for (index, b) in f.code.iter().enumerate() {
            if trace.is_some() {
                writeln!(output, "    frame.visit({index});").unwrap();
            }
            if metered {
                output.push_str("    charge(budget)?;\n");
            }
            writeln!(
                output,
                "    let v_{}: {} = {};",
                b.name,
                rust_ty(&b.ty),
                expr(&b.op, wrapped)
            )
            .unwrap();
        }
        if trace.is_some() {
            writeln!(output, "    frame.visit({});", f.code.len()).unwrap();
        }
        if metered {
            output.push_str("    charge(budget)?;\n");
        }
        if trace.is_some() {
            output.push_str("    std::mem::forget(frame);\n");
        }
        writeln!(output, "    Ok({})\n}}", f.ret).unwrap();
    }
    output
}
