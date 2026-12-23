use super::*;

/// A compare-and-swap on one binding. The precondition applies to the RHS only.
/// Recheck the whole proposed program, including calls and the final return.
pub fn patch(src: &str, edit: &Value) -> Result<String> {
    let field = |k: &str| {
        edit.get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| error("E_EDIT", 0, k))
    };
    let (func, binding, expect, replace) = (
        field("function")?,
        field("binding")?,
        field("expect")?,
        field("replace")?,
    );
    if edit.as_object().map(|o| o.len()) != Some(4)
        || replace.contains(['\r', '\n'])
        || replace.trim().is_empty()
        || parse::scan(replace, 0, replace, true).is_err()
    {
        return Err(error("E_EDIT", 0, "one RHS only"));
    }
    let (_, ast, _) = parse::parse(src, &mut Default::default(), 0, None, true)?;
    let mut matches = ast
        .iter()
        .filter(|f| f.name == func)
        .flat_map(|f| &f.code)
        .filter(|v| v.name == binding);
    let inst = matches
        .next()
        .ok_or_else(|| error("E_TARGET", 0, binding))?;
    if matches.next().is_some() {
        return Err(error("E_AMBIGUOUS", inst.line, binding));
    }
    if inst.rhs.join(" ") != expect {
        return Err(json!({"code":"E_STALE","line":inst.line,"actual":inst.rhs.join(" ")}));
    }
    // Replace just the operand span. Preserve comments, CRLF and final newline.
    let start = inst.rhs[0].as_ptr() as usize - src.as_ptr() as usize;
    let last = inst.rhs.last().unwrap();
    let end = last.as_ptr() as usize - src.as_ptr() as usize + last.len();
    let mut text = src.to_owned();
    text.replace_range(start..end, replace.trim());
    compile(&text)?;
    Ok(text)
}

/// Resolve a batch against the same bytes used for inspection. The caller
/// must check the complete staged project before publishing it.
pub fn patch_project(root: &str, entry: &str, batch: &Value) -> Result<BTreeMap<String, String>> {
    Ok(prepare_project(root, entry, batch)?.1)
}

pub fn prepare_project(
    root: &str,
    entry: &str,
    batch: &Value,
) -> Result<(Program, BTreeMap<String, String>)> {
    let invalid = || error("E_EDIT", 0, "expected revision and nonempty edits");
    let edits = batch["edits"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(invalid)?;
    let revision = batch["revision"].as_str().ok_or_else(invalid)?;
    if batch.as_object().map(|o| o.len()) != Some(2) {
        return Err(invalid());
    }
    let (program, mut files) = project::snapshot(root, entry)?;
    if revision != program.revision {
        return Err(error("E_STALE", 0, program.revision));
    }
    let mut pending = BTreeMap::new();
    for edit in edits {
        let field = |k: &str| edit[k].as_str().ok_or_else(|| error("E_EDIT", 0, k));
        let module = field("module")?;
        let function = field("function")?;
        let binding = field("binding")?;
        let replace = field("replace")?;
        let tokens = parse::scan(replace, 0, replace, true).map_err(|_| invalid())?;
        if edit.as_object().map(|o| o.len()) != Some(5)
            || replace.contains(['\n', '\r'])
            || tokens.is_empty()
            || (binding == "@signature"
                && !matches!(tokens.as_slice(),["fn",name,..,"->",_] if *name==function))
        {
            return Err(error("E_EDIT", 0, "one RHS or same-name signature"));
        }
        if pending
            .insert(
                (module, function, binding),
                (field("expect")?, replace.trim()),
            )
            .is_some()
        {
            return Err(error("E_EDIT", 0, "duplicate target"));
        }
    }
    // A validated declaration or RHS occupies one distinct physical line.
    let mut changes = Vec::new();
    for (path, src) in &files {
        let mut spans = Vec::new();
        let mut function = "";
        for (i, line) in src.lines().enumerate() {
            let tokens = parse::scan(src, i + 1, line, false)?;
            let (binding, span) = match tokens.as_slice() {
                [name, "=", _, ..] => (*name, &tokens[2..]),
                ["fn", name, ..] => {
                    function = name;
                    ("@signature", tokens.as_slice())
                }
                _ => continue,
            };
            let Some((expect, replace)) = pending.remove(&(path.as_str(), function, binding))
            else {
                continue;
            };
            let actual = span.join(" ");
            if actual != expect {
                return Err(json!({"code":"E_STALE","module":path,"line":i+1,"actual":actual}));
            }
            let start = span[0].as_ptr() as usize - src.as_ptr() as usize;
            let last = span.last().unwrap();
            let end = last.as_ptr() as usize - src.as_ptr() as usize + last.len();
            spans.push((start..end, replace));
        }
        changes.push(spans);
    }
    if let Some(((module, function, binding), _)) = pending.first_key_value() {
        return Err(
            json!({"code":"E_TARGET","module":module,"function":function,"binding":binding}),
        );
    }
    for (src, spans) in files.values_mut().zip(changes) {
        for (range, replacement) in spans.into_iter().rev() {
            src.replace_range(range, replacement);
        }
    }
    Ok((program, files))
}

impl Program {
    fn facts(&self, f: &Typed) -> Value {
        let params: Vec<_> = f.params.iter().map(|(name, t)| (name, t.name())).collect();
        let calls: Vec<_> = f.calls.iter().map(|s| self.display_name(s)).collect();
        json!({"params":params,"output":f.out.name(),"moves":f.moves,"calls":calls,
            "max_steps":(!f.dynamic).then_some(f.steps),"max_depth":f.depth})
    }

    /// Batch edits preserve module order, declarations and function identities.
    pub fn preview(&self, next: &Program, bytes: usize) -> Result<String> {
        let mut affected = BTreeSet::new();
        let mut direct = BTreeSet::new();
        if self.funcs.len() != next.funcs.len() {
            return Err(error("E_EDIT", 0, "function inventory changed"));
        }
        for (i, (a, b)) in self.funcs.iter().zip(&next.funcs).enumerate() {
            if a.name != b.name || self.display_name(&a.name) != next.display_name(&b.name) {
                return Err(error("E_EDIT", 0, "function identity changed"));
            }
            if a.params != b.params
                || a.out != b.out
                || a.calls != b.calls
                || a.moves != b.moves
                || a.code
                    .iter()
                    .map(|v| (&v.text, &v.ty))
                    .ne(b.code.iter().map(|v| (&v.text, &v.ty)))
            {
                direct.insert(i);
            }
        }
        let mut pending: Vec<_> = direct.iter().copied().collect();
        while let Some(i) = pending.pop() {
            if affected.insert(i) {
                pending.extend(&self.callers[i]);
                pending.extend(&next.callers[i]);
            }
        }
        let fallback = || {
            let result =
                json!({"revision":self.revision,"candidate":next.revision,"omitted":affected.len(),
                "changes":[],"tests":[],"suite":"full","effects":"unknown"})
                .to_string();
            if result.len() + 1 > bytes {
                Err(json!({"code":"E_LIMIT","minimum_bytes":result.len()+1,"suite":"full"}))
            } else {
                Ok(result)
            }
        };
        let old_tests: BTreeSet<_> = self.tests().map(|(name, _)| name).collect();
        let tests: BTreeSet<_> = next.tests().map(|(name, _)| name).collect();
        let mut full = old_tests != tests
            || self
                .funcs
                .iter()
                .chain(&next.funcs)
                .any(|f| !f.io.is_empty());
        let mut changes = Vec::new();
        let mut selected = Vec::new();
        let mut size = 0;
        for &i in &affected {
            let a = &self.funcs[i];
            let b = &next.funcs[i];
            let name = self.display_name(&a.name);
            if tests.contains(a.name.as_str()) {
                selected.push(name.clone());
            }
            full |= a.dynamic || b.dynamic;
            let change = json!({"function":name,"direct":direct.contains(&i),"before":self.facts(a),"after":next.facts(b)});
            size += change.to_string().len();
            if size > bytes {
                return fallback();
            }
            changes.push(change);
        }
        // An edited function may lose its only test caller in this batch.
        let mut covered = BTreeSet::new();
        let indices: BTreeMap<_, _> = affected
            .iter()
            .map(|&i| (next.funcs[i].name.as_str(), i))
            .collect();
        pending.extend(tests.iter().filter_map(|name| indices.get(name)));
        while let Some(i) = pending.pop() {
            if covered.insert(i) {
                pending.extend(
                    next.funcs[i]
                        .calls
                        .iter()
                        .filter_map(|s| indices.get(s.as_str())),
                );
            }
        }
        full |= !direct.is_subset(&covered);
        let result=json!({"revision":self.revision,"candidate":next.revision,"changes":changes,"omitted":0,
            "tests":selected,"suite":if full{"full"}else{"focused"},"effects":if full{"unknown"}else{"pure"}}).to_string();
        if result.len() + 1 > bytes {
            fallback()
        } else {
            Ok(result)
        }
    }
}
