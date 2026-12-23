use super::*;

pub(super) struct Signature {
    pub(super) symbol: String,
    inputs: Vec<Ty>,
    out: Ty,
    pub(super) index: usize,
    line: usize,
}
impl Signature {
    pub(super) fn types(&self) -> Value {
        json!({"inputs":self.inputs.iter().map(Ty::name).collect::<Vec<_>>(),"output":self.out.name()})
    }
    pub(super) fn new(f: &Func, index: usize) -> Self {
        Self {
            symbol: f.name.clone(),
            inputs: f.params.iter().map(|p| p.1.clone()).collect(),
            out: f.out.clone(),
            index,
            line: f.line,
        }
    }
}
type Sigs = BTreeMap<String, std::rc::Rc<Signature>>;
type Site<'s> = (usize, &'s str);
struct Env<'s> {
    src: &'s str,
    enums: &'s Enums,
    variants: Vec<(String, String)>,
    pending: BTreeMap<String, usize>,
    locals: BTreeMap<String, (Ty, Option<Site<'s>>)>,
    calls: BTreeSet<String>,
    taken: BTreeMap<String, BTreeMap<String, Site<'s>>>,
}
impl<'s> Env<'s> {
    fn bind(&mut self, name: &str, ty: Ty, line: usize) -> Result<()> {
        if matches!(ty, Ty::Optional | Ty::Outcome) {
            self.pending.insert(name.into(), line);
        }
        if self.locals.insert(name.into(), (ty, None)).is_some() {
            return Err(error("E_DUP", line, name));
        }
        Ok(())
    }
    fn infer_comparable(&self, s: &str) -> Option<Ty> {
        if s.starts_with('"') {
            return Some(Ty::Text);
        }
        match self.locals.get(s) {
            Some((Ty::Text, _)) => Some(Ty::Text),
            Some((Ty::Enum(owner), _)) => Some(Ty::Enum(owner.clone())),
            _ => s.split_once('.').map(|(owner, _)| Ty::Enum(owner.into())),
        }
    }
    fn value(&mut self, v: &'s str, expected: Ty, line: usize, take: bool) -> Result<Operand> {
        let variant = v.split_once('.').or_else(|| match &expected {
            Ty::Enum(owner)
                if !self.locals.contains_key(v) && self.enums[owner].contains_key(v) =>
            {
                Some((owner.as_str(), v))
            }
            _ => None,
        });
        let (actual, operand) = if v.starts_with('"') {
            (
                Ty::Text,
                Operand::Text(serde_json::from_str(v).map_err(|_| {
                    located(
                        self.src,
                        line,
                        v,
                        error("E_TEXT", line, "invalid JSON string"),
                    )
                })?),
            )
        } else if let Some((owner, key)) = variant {
            if !self
                .enums
                .get(owner)
                .is_some_and(|variants| variants.contains_key(key))
            {
                return Err(located(self.src, line, v, error("E_UNKNOWN", line, v)));
            }
            self.variants.push((owner.into(), key.into()));
            (
                Ty::Enum(owner.into()),
                Operand::Variant(owner.into(), key.into()),
            )
        } else if let Ok(i) = v.parse::<i64>() {
            (Ty::Int, Operand::Int(i))
        } else if let Ok(b) = v.parse::<bool>() {
            (Ty::Bool, Operand::Bool(b))
        } else {
            let (ty, moved) = self
                .locals
                .get_mut(v)
                .ok_or_else(|| located(self.src, line, v, error("E_UNKNOWN", line, v)))?;
            self.pending.remove(v);
            let first_field = self
                .taken
                .get(v)
                .and_then(|fields| fields.values().min().copied());
            if let Some((at, first)) = moved.or(first_field) {
                return Err(located(
                    self.src,
                    line,
                    v,
                    json!({"code":"E_MOVED","line":line,"value":v,"moved_at":at,"related":span(self.src,at,first)}),
                ));
            }
            if expected.borrowed_owner().as_ref() == Some(&*ty) {
                return Ok(Operand::Borrow(v.to_owned()));
            }
            if !take && ty.borrowed_owner().as_ref() == Some(&expected) {
                return Ok(Operand::Local(v.to_owned()));
            }
            if matches!(ty, Ty::Text | Ty::Buf | Ty::TextBuf | Ty::Record(_)) && take {
                *moved = Some((line, v))
            }
            (ty.clone(), Operand::Local(v.to_owned()))
        };
        if actual != expected {
            return Err(
                json!({"code":"E_TYPE","line":line,"value":v,"expected":expected.name(),"actual":actual.name(),"span":span(self.src,line,v)}),
            );
        }
        Ok(operand)
    }
    fn args(&mut self, args: &[&'s str], sig: &Signature, line: usize) -> Result<Vec<Operand>> {
        arity(line, sig.inputs.len(), args.len()).map_err(|mut e| {
            e["declared_at"] = json!(sig.line);
            e
        })?;
        // Moves persist in locals. Reads overlap all arguments but end at this call.
        let mut reads = BTreeSet::new();
        let mut values = Vec::with_capacity(args.len());
        for (&arg, ty) in args.iter().zip(&sig.inputs) {
            let borrowed = ty.borrowed_owner().is_some();
            let value = self.value(arg, ty.clone(), line, !borrowed)?;
            if borrowed {
                reads.insert(arg);
            } else if matches!(ty, Ty::Buf | Ty::TextBuf)
                && let Some(&read) = reads.get(arg)
            {
                return Err(located(
                    self.src,
                    line,
                    read,
                    json!({"code":"E_MOVED","line":line,"value":read,"moved_at":line,"related":span(self.src,line,arg)}),
                ));
            }
            values.push(value);
        }
        Ok(values)
    }
    fn instruction(&mut self, v: &Inst<'s>, sigs: &Sigs, records: &Records) -> Result<(Op, Ty)> {
        use Ty::*;
        let n = v.line;
        let op = v.rhs[0];
        let a = &v.rhs[1..];
        let src = self.src;
        let at = |token: &str, e| located(src, n, token, e);
        let sig = |name: &str| {
            sigs.get(name)
                .map(std::rc::Rc::as_ref)
                .ok_or_else(|| at(name, error("E_CALLEE", n, name)))
        };
        let &(_, kind, roles) = OPERATIONS
            .iter()
            .find(|entry| entry.0 == op)
            .ok_or_else(|| at(op, error("E_OP", n, op)))?;
        if let Some(expected) = fixed_arity(roles) {
            arity(n, expected, a.len()).map_err(|e| at(op, e))?;
        }
        if let Kind::Bin(Binary::Eq) = kind
            && let Some(t) = self
                .infer_comparable(a[0])
                .or_else(|| self.infer_comparable(a[1]))
        {
            return Ok((
                Op::Bin(
                    Binary::Eq,
                    self.value(a[0], t.clone(), n, false)?,
                    self.value(a[1], t, n, false)?,
                ),
                Bool,
            ));
        }
        let mut value = |i: usize| {
            let (ty, take) = roles[i].value().expect("value argument");
            self.value(a[i], ty, n, take)
        };
        Ok(match kind {
            Kind::Bin(kind) => {
                let ty = if matches!(kind, Binary::Lt | Binary::Eq) {
                    Bool
                } else {
                    Int
                };
                (Op::Bin(kind, value(0)?, value(1)?), ty)
            }
            Kind::Make => {
                let (&name, args) = a
                    .split_first()
                    .ok_or_else(|| error("E_ARITY", n, "make type fields"))?;
                let fields = records
                    .get(name)
                    .ok_or_else(|| at(name, error("E_TYPE_NAME", n, name)))?;
                let mut seen = BTreeSet::new();
                let mut values = Vec::new();
                for arg in args {
                    let (field, raw) = arg
                        .split_once(':')
                        .ok_or_else(|| at(arg, error("E_FIELD", n, arg)))?;
                    let ty = fields
                        .get(field)
                        .ok_or_else(|| at(field, error("E_FIELD", n, field)))?;
                    if !seen.insert(field)
                        || raw.is_empty()
                        || (!raw.starts_with('"') && raw.contains(':'))
                    {
                        return Err(at(field, error("E_FIELD", n, field)));
                    }
                    values.push((field.to_owned(), self.value(raw, ty.clone(), n, true)?));
                }
                if values.len() != fields.len() {
                    return Err(error("E_FIELD", n, "missing field"));
                }
                (Op::Make(name.to_owned(), values), Record(name.to_owned()))
            }
            operation @ (Kind::Read | Kind::Take) => {
                let (owner, field) = (a[0], a[1]);
                let (ty, moved) = self
                    .locals
                    .get(owner)
                    .ok_or_else(|| at(owner, error("E_UNKNOWN", n, owner)))?;
                let Record(name) = ty else {
                    let mut e = at(owner, error("E_TYPE", n, "expected record"));
                    e["expected"] = json!("record");
                    e["actual"] = json!(ty.name());
                    return Err(e);
                };
                let kind = records[name]
                    .get(field)
                    .ok_or_else(|| at(field, error("E_FIELD", n, field)))?;
                let prior = self.taken.get(owner).and_then(|fields| fields.get(field));
                if let Some((at, first)) = moved.as_ref().or(prior) {
                    return Err(
                        json!({"code":"E_MOVED","line":n,"value":owner,"field":field,"moved_at":at,"span":span(src,n,owner),"related":span(src,*at,first)}),
                    );
                }
                match (operation, kind) {
                    (Kind::Read, Int | Bool | Optional | Outcome) => {
                        (Op::Read(owner.to_owned(), field.to_owned()), kind.clone())
                    }
                    (Kind::Take, Buf | TextBuf | Text) => {
                        self.taken
                            .entry(owner.to_owned())
                            .or_default()
                            .insert(field.to_owned(), (n, owner));
                        (Op::Take(owner.to_owned(), field.to_owned()), kind.clone())
                    }
                    _ => {
                        let mut e =
                            at(field, error("E_TYPE", n, "read scalar or take buffer/text"));
                        e["expected"] = if matches!(operation, Kind::Read) {
                            json!(["i64", "bool", "option<i64>", "result<i64>"])
                        } else {
                            json!(["buf", "buf<text>", "text"])
                        };
                        e["actual"] = json!(kind.name());
                        return Err(e);
                    }
                }
            }
            Kind::Buffer => (Op::Buffer, Buf),
            Kind::Filter => (Op::Filter(value(0)?, value(1)?), Buf),
            Kind::TextBuffer => (Op::TextBuffer, TextBuf),
            Kind::TextAppend => (Op::TextAppend(value(0)?, value(1)?), TextBuf),
            Kind::TextFilter => (Op::TextFilter(value(0)?, value(1)?), TextBuf),
            Kind::TextGet => (Op::TextGet(value(0)?, value(1)?), Text),
            Kind::TextLen => (Op::TextLen(value(0)?), Int),
            Kind::ParseDecimal => (Op::ParseDecimal(value(0)?, value(1)?), Int),
            Kind::FormatDecimal => (Op::FormatDecimal(value(0)?, value(1)?), Text),
            Kind::Scale => (Op::Scale(value(0)?, value(1)?, value(2)?), Int),
            Kind::Concat => (Op::Concat(value(0)?, value(1)?), Text),
            Kind::ReadFile => (Op::ReadFile(value(0)?), Text),
            Kind::Bytes => (Op::Bytes(value(0)?), Int),
            Kind::Scalars => (Op::Scalars(value(0)?), Int),
            Kind::Len => (Op::Len(value(0)?), Int),
            Kind::Present => (Op::Present(value(0)?), Optional),
            Kind::Absent => (Op::Absent, Optional),
            Kind::IsSome => (Op::IsSome(value(0)?), Bool),
            Kind::Lookup => (Op::Lookup(value(0)?, value(1)?), Optional),
            Kind::TryGet => (Op::TryGet(value(0)?, value(1)?), Outcome),
            Kind::UnwrapOr => (Op::UnwrapOr(value(0)?, value(1)?), Int),
            Kind::Recover => (Op::Recover(value(0)?, value(1)?), Int),
            Kind::Get => {
                let data = value(0)?;
                let index = value(1)?;
                (Op::Get(data, index), Int)
            }
            Kind::Find => {
                let data = value(0)?;
                let predicate = sig(a[1])?;
                if predicate.inputs != [Int] || predicate.out != Bool {
                    let mut e = at(
                        a[1],
                        error(
                            "E_TYPE",
                            n,
                            "find predicate must take one i64 and return bool",
                        ),
                    );
                    e["expected"] = json!({"inputs":["i64"],"output":"bool"});
                    e["actual"] = predicate.types();
                    e["declared_at"] = json!(predicate.line);
                    return Err(e);
                }
                self.calls.insert(predicate.symbol.clone());
                (Op::Find(data, predicate.symbol.clone()), Optional)
            }
            Kind::Fold => {
                let data = value(0)?;
                let seed = value(1)?;
                let step = sig(a[2])?;
                if step.inputs != [Int, Int] || step.out != Int {
                    let mut e = at(
                        a[2],
                        error(
                            "E_TYPE",
                            n,
                            "fold step must take two i64 values and return i64",
                        ),
                    );
                    e["expected"] = json!({"inputs":["i64","i64"],"output":"i64"});
                    e["actual"] = step.types();
                    e["declared_at"] = json!(step.line);
                    return Err(e);
                }
                self.calls.insert(step.symbol.clone());
                (Op::Fold(data, seed, step.symbol.clone()), Int)
            }
            Kind::Set => {
                let data = value(0)?;
                let index = value(1)?;
                let item = value(2)?;
                (Op::Set(data, index, item), Buf)
            }
            Kind::Push => {
                let data = value(0)?;
                (Op::Push(data, value(1)?), Buf)
            }
            Kind::Select => (Op::Select(value(0)?, value(1)?, value(2)?), Int),
            Kind::Call => {
                let (&name, rest) = a
                    .split_first()
                    .ok_or_else(|| error("E_CALLEE", n, "missing name"))?;
                let callee = sig(name)?;
                self.calls.insert(callee.symbol.clone());
                (
                    Op::Call(callee.symbol.clone(), self.args(rest, callee, n)?),
                    callee.out.clone(),
                )
            }
            Kind::Match => {
                let Some((&test, tail)) = a.split_first() else {
                    return Err(error(
                        "E_ARITY",
                        n,
                        "match enum variant:function ... [args]",
                    ));
                };
                let Some(Enum(owner)) = self.infer_comparable(test) else {
                    let actual = self
                        .locals
                        .get(test)
                        .map(|(ty, _)| ty.name())
                        .or_else(|| {
                            if test.starts_with('"') {
                                Some("text")
                            } else if test.parse::<i64>().is_ok() {
                                Some("i64")
                            } else if test.parse::<bool>().is_ok() {
                                Some("bool")
                            } else {
                                None
                            }
                        })
                        .ok_or_else(|| at(test, error("E_UNKNOWN", n, test)))?;
                    return Err(at(
                        test,
                        json!({"code":"E_TYPE","line":n,"expected":"enum","actual":actual}),
                    ));
                };
                let test = self.value(test, Enum(owner.clone()), n, false)?;
                let variants = &self.enums[&owner];
                let mut arms = Vec::new();
                let mut seen = BTreeSet::new();
                let mut first: Option<(&str, &Signature)> = None;
                for &arm in tail {
                    if arm.starts_with('"') {
                        break;
                    }
                    let Some((key, name)) = arm.split_once(':') else {
                        break;
                    };
                    if !variants.contains_key(key) {
                        return Err(at(arm, error("E_UNKNOWN", n, key)));
                    }
                    if !seen.insert(key) {
                        return Err(at(arm, error("E_BRANCH", n, "duplicate arm")));
                    }
                    let target = sig(name)?;
                    let (original, reference) = *first.get_or_insert((arm, target));
                    if target.inputs != reference.inputs || target.out != reference.out {
                        let mut e = at(arm, error("E_BRANCH", n, "arm signatures must match"));
                        e["expected"] = reference.types();
                        e["actual"] = target.types();
                        e["related"] = span(src, n, original);
                        return Err(e);
                    }
                    self.calls.insert(target.symbol.clone());
                    arms.push((
                        Operand::Variant(owner.clone(), key.into()),
                        target.symbol.clone(),
                    ));
                }
                if arms.len() != variants.len() {
                    return Err(at(op, error("E_BRANCH", n, "missing arm")));
                }
                let (_, target) = first.expect("nonempty enum");
                let args = self.args(&tail[arms.len()..], target, n)?;
                (Op::Match { test, arms, args }, target.out.clone())
            }

            Kind::Branch => {
                let [_, yes, no, rest @ ..] = a else {
                    return Err(error("E_ARITY", n, "branch condition yes_fn no_fn [args]"));
                };
                let (yes, no) = (*yes, *no);
                let test = value(0)?;
                let target = sig(yes)?;
                let other = sig(no)?;
                if target.inputs != other.inputs || target.out != other.out {
                    let mut e = at(no, error("E_BRANCH", n, "both signatures must match"));
                    e["expected"] = target.types();
                    e["actual"] = other.types();
                    e["related"] = span(src, n, yes);
                    return Err(e);
                }
                self.calls
                    .extend([target.symbol.clone(), other.symbol.clone()]);
                // The two paths are exclusive and take identical arguments.
                let args = self.args(rest, target, n)?;
                (
                    Op::Branch {
                        test,
                        yes: target.symbol.clone(),
                        no: other.symbol.clone(),
                        args,
                    },
                    target.out.clone(),
                )
            }
        })
    }
}
fn arity(line: usize, expected: usize, actual: usize) -> Result<()> {
    if expected != actual {
        return Err(json!({"code":"E_ARITY","line":line,"expected":expected,"actual":actual}));
    }
    Ok(())
}
pub(super) fn function(
    src: &str,
    f: &Func,
    sigs: &Sigs,
    records: &Records,
    enums: &Enums,
) -> Result<Typed> {
    let mut env = Env {
        src,
        enums,
        variants: vec![],
        pending: BTreeMap::new(),
        locals: BTreeMap::new(),
        calls: BTreeSet::new(),
        taken: BTreeMap::new(),
    };
    for (name, t) in &f.params {
        env.bind(name, t.clone(), f.line)?
    }
    let mut code = Vec::with_capacity(f.code.len());
    for v in &f.code {
        let (op, ty) = env.instruction(v, sigs, records)?;
        env.bind(&v.name, ty.clone(), v.line)?;
        code.push(Binding {
            line: v.line,
            name: v.name.clone(),
            text: v.rhs.join(" "),
            ty,
            op,
        });
    }
    let ret = env.value(f.ret.1, f.out.clone(), f.ret.0, true)?;
    if let Some((name, line)) = env.pending.first_key_value() {
        return Err(error("E_UNHANDLED", *line, name));
    }
    let mut moves = Vec::new();
    for (name, (_, site)) in env.locals {
        if let Some((line, _)) = site {
            moves.push((name, line));
        }
    }
    for (owner, fields) in env.taken {
        for (field, (line, _)) in fields {
            moves.push((format!("{owner}.{field}"), line));
        }
    }
    moves.sort_by_key(|(_, line)| *line);
    Ok(Typed {
        io: BTreeSet::new(),
        return_line: f.ret.0,
        moves,
        line: f.line,
        variants: env.variants,
        name: f.name.clone(),
        params: f.params.clone(),
        out: f.out.clone(),
        code,
        ret,
        result_text: f.ret.1.to_owned(),
        calls: env.calls,
        steps: 1,
        dynamic: false,
        depth: 1,
    })
}

pub(super) fn costs(funcs: &mut [Typed], parsed: &[Func], sigs: &Sigs) -> Result<Vec<Vec<usize>>> {
    let mut callers = vec![Vec::new(); funcs.len()];
    let mut pending = Vec::with_capacity(funcs.len());
    let mut ready = std::collections::VecDeque::new();
    for (index, f) in funcs.iter().enumerate() {
        pending.push(f.calls.len());
        if f.calls.is_empty() {
            ready.push_back(index);
        }
        for name in &f.calls {
            callers[sigs[name].index].push(index);
        }
    }

    while let Some(index) = ready.pop_front() {
        let f = &funcs[index];
        let callee = |name: &str| &funcs[sigs[name].index];
        let mut io: BTreeSet<_> = f
            .calls
            .iter()
            .flat_map(|name| callee(name).io.iter().copied())
            .collect();
        let mut dynamic = f.calls.iter().any(|name| callee(name).dynamic);
        let mut steps = 1; // ret
        let mut depth = 1;
        // Graph edges are distinct, but each call site contributes to the cost.
        for (binding, inst) in f.code.iter().zip(&parsed[index].code) {
            let (nested, chain) = match &binding.op {
                Op::ReadFile(_) => {
                    io.insert(Capability::FileRead);
                    (0, 0)
                }
                Op::Find(_, step) | Op::Fold(_, _, step) => {
                    dynamic = true;
                    (0, callee(step).depth)
                }
                Op::Filter(..) | Op::TextAppend(..) | Op::TextFilter(..) => {
                    dynamic = true;
                    (0, 0)
                }
                Op::Call(name, _) => (callee(name).steps, callee(name).depth),
                Op::Match { arms, .. } => arms.iter().fold((0, 0), |(steps, depth), (_, name)| {
                    let f = callee(name);
                    (steps.max(f.steps), depth.max(f.depth))
                }),
                Op::Branch { yes, no, .. } => (
                    callee(yes).steps.max(callee(no).steps),
                    callee(yes).depth.max(callee(no).depth),
                ),
                _ => (0, 0),
            };
            steps += 1 + nested;
            depth = depth.max(1 + chain);
            if steps > MAX_STEPS || depth > 64 {
                return Err(json!({"code":"E_LIMIT","function":f.name,"line":inst.line,
                    "max_steps":steps,"max_depth":depth}));
            }
        }
        funcs[index].io = io;
        funcs[index].dynamic = dynamic;
        funcs[index].steps = steps;
        funcs[index].depth = depth;
        for &caller in &callers[index] {
            pending[caller] -= 1;
            if pending[caller] == 0 {
                ready.push_back(caller);
            }
        }
    }

    // Follow unresolved edges until a node repeats, skipping callers outside the cycle.
    if let Some(mut index) = pending.iter().position(|&n| n > 0) {
        let mut seen = vec![false; funcs.len()];
        while !seen[index] {
            seen[index] = true;
            index = funcs[index]
                .calls
                .iter()
                .map(|name| sigs[name].index)
                .find(|&next| pending[next] > 0)
                .expect("pending callee");
        }
        return Err(
            json!({"code":"E_CYCLE","function":funcs[index].name,"line":parsed[index].line}),
        );
    }
    Ok(callers)
}

pub(super) fn desktop(
    view: Desktop,
    funcs: &[Func],
    records: &Records,
    enums: &Enums,
) -> Result<()> {
    use Ty::{Bool, Buf, Int, Record};
    let fields = |name: &str, expected: &[(&str, Ty)]| {
        if records.get(name).is_some_and(|fields| {
            fields.len() == expected.len()
                && expected
                    .iter()
                    .all(|(key, ty)| fields.get(*key) == Some(ty))
        }) {
            Ok(())
        } else {
            Err(error("E_DESKTOP", 0, name))
        }
    };
    let entry = |name: &str, params: &[Ty], out: Ty| {
        let f = funcs
            .iter()
            .find(|f| f.name == name)
            .ok_or_else(|| error("E_DESKTOP", 0, name))?;
        if f.out != out || !f.params.iter().map(|(_, ty)| ty).eq(params) {
            return Err(error("E_DESKTOP", f.line, name));
        }
        Ok(())
    };
    let action = match funcs
        .iter()
        .find(|f| f.name == "update")
        .and_then(|f| f.params.get(1))
    {
        Some((_, Ty::Enum(owner))) => {
            let names = if view == Desktop::Meter {
                ["reset", "remove", "add"]
            } else {
                ["select", "edit", "undo"]
            };
            let variants = &enums[owner];
            if variants.len() != 3
                || names
                    .iter()
                    .enumerate()
                    .any(|(i, k)| variants.get(*k) != Some(&(i as i64)))
            {
                return Err(error("E_ACTION", 0, owner));
            }
            Ty::Enum(owner.clone())
        }
        _ => Int,
    };
    let display = Record("display".into());
    let state = match view {
        Desktop::Meter => {
            fields("display", &[("used", Int), ("left", Int), ("unit", Int)])?;
            entry("view", &[Int], display)?;
            Int
        }
        Desktop::List | Desktop::CheckedSumEdit => {
            let index = if view == Desktop::CheckedSumEdit
                && records.get("state").and_then(|r| r.get("undo_index")) == Some(&Ty::Optional)
            {
                Ty::Optional
            } else {
                Int
            };
            if view == Desktop::CheckedSumEdit {
                fields(
                    "delta",
                    &[
                        ("selected", Int),
                        ("index", index.clone()),
                        ("value", Int),
                        ("undo_index", index.clone()),
                        ("undo_value", Int),
                    ],
                )?;
                entry(
                    "plan_edit",
                    &[
                        Ty::BorrowedBuf,
                        Int,
                        index.clone(),
                        Int,
                        action.clone(),
                        Int,
                    ],
                    Record("delta".into()),
                )?;
            }
            fields(
                "state",
                &[
                    ("data", Buf),
                    ("selected", Int),
                    ("sum", Int),
                    ("undo_index", index.clone()),
                    ("undo_value", Int),
                ],
            )?;
            fields(
                "display",
                &[("selected", Int), ("sum", Int), ("can_undo", Bool)],
            )?;
            entry("view", &[Int, Int, index], display)?;
            Record("state".into())
        }
    };
    entry("init", &[], state.clone())?;
    entry("update", &[state.clone(), action, Int], state)
}
