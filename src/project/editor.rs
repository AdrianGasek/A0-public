use super::*;

/// One per document. Start a revision before dispatching work. Only publish
/// the value returned by accept on the editor thread.
#[derive(Default)]
pub struct Document {
    revision: u64,
    pending: bool,
}

impl Document {
    pub fn begin(&mut self) -> u64 {
        self.revision = self.revision.checked_add(1).expect("revision exhausted");
        self.pending = true;
        self.revision
    }

    pub fn cancel(&mut self, revision: u64) {
        if revision == self.revision {
            self.pending = false;
        }
    }

    pub fn accept(&mut self, response: Value) -> Option<Value> {
        if self.pending && response["revision"].as_u64() == Some(self.revision) {
            self.pending = false;
            Some(response)
        } else {
            None
        }
    }
}

/// Check an unsaved entry and query a zero-based (line, UTF-16 column).
pub fn query(
    project: Option<(&str, &str)>,
    source: String,
    revision: u64,
    pos: (u64, u64),
) -> Value {
    query_with_cache(project, source, revision, pos, None)
}

impl ProjectCache {
    /// Check an unsaved entry while reusing compatible bodies from the
    /// previous successful project. Editor revision gating is unchanged.
    pub fn query(
        &mut self,
        root: &str,
        file: &str,
        source: String,
        revision: u64,
        pos: (u64, u64),
    ) -> Value {
        query_with_cache(Some((root, file)), source, revision, pos, Some(self))
    }
}

fn query_with_cache(
    project: Option<(&str, &str)>,
    source: String,
    revision: u64,
    pos: (u64, u64),
    cache: Option<&mut ProjectCache>,
) -> Value {
    let mut loader = Loader::default();
    let result = if let Some((root, file)) = project {
        loader.overlay = Some(source.clone());
        loader.check_cached(root, file, cache)
    } else {
        compile(&source)
    };
    match result {
        Err(mut e) => {
            let src = match e["module"].as_str() {
                None => Some(&source),
                Some(path) => loader
                    .modules
                    .iter()
                    .find(|m| m.path == path)
                    .map(|m| &m.source)
                    .or_else(|| project.filter(|(_, file)| *file == path).map(|_| &source)),
            };
            if let Some(src) = src {
                for key in ["span", "related"] {
                    if let Some(start) = e[key]["start"].as_u64()
                        && let Some(prefix) = src.get(..start as usize)
                    {
                        e[key]["utf16"] =
                            json!(prefix.rsplit('\n').next().unwrap().encode_utf16().count());
                    }
                }
            }
            json!({"revision":revision,"diagnostic":e,"symbol":null})
        }
        Ok(p) => {
            json!({"revision":revision,"diagnostic":null,"symbol":lookup(&p,&source,loader.modules.last(),pos)})
        }
    }
}

fn location(module: &str, line: usize, row: &str, name: &str) -> Value {
    let offset = name.as_ptr() as usize - row.as_ptr() as usize;
    json!({"module":module,"line":line-1,"utf16":row[..offset].encode_utf16().count()})
}

fn lookup(
    p: &Program,
    src: &str,
    entry: Option<&Module>,
    (line, col): (u64, u64),
) -> Option<Value> {
    let n = usize::try_from(line).ok()?.checked_add(1)?;
    let row = src.lines().nth(n - 1)?;
    let tokens = parse::scan(src, n, row, false).ok()?;
    let hit = |s: &str| {
        let start = s.as_ptr() as usize - row.as_ptr() as usize;
        let left = row[..start].encode_utf16().count() as u64;
        (left..left + s.encode_utf16().count() as u64).contains(&col)
    };
    let i = tokens.iter().position(|t| hit(t))?;
    let module = entry.map_or("", |m| &m.path);
    let function = |name: &str| {
        let target = p.funcs.iter().find(|t| t.name == name)?;
        let definition = if let Some((path, _, site)) = p.locations.get(name) {
            // Function names follow only whitespace and the ASCII fn keyword.
            json!({"module":path,"line":target.line-1,"utf16":site["column"].as_u64()?-1})
        } else {
            let decl = src.lines().nth(target.line - 1)?;
            location(
                "",
                target.line,
                decl,
                parse::scan(src, target.line, decl, false).ok()?[1],
            )
        };
        Some(
            json!({"definition":definition,"hover":{"function":p.display_name(name),"output":target.out.name(),"moves":target.moves}}),
        )
    };
    if let Some(import) = entry.and_then(|m| m.imports.iter().find(|a| a.line == n)) {
        return (i >= 2 && [import.alias.as_str(), import.name.as_str()].contains(&tokens[i]))
            .then(|| function(&symbol(import.target, &import.name)))?;
    }
    let f = p
        .funcs
        .iter()
        .rev()
        .find(|t| t.line <= n && !t.name.starts_with(|c: char| c.is_ascii_digit()))?;
    let header = src.lines().nth(f.line - 1)?;
    let mut locals = BTreeMap::new();
    for ((name, ty), arg) in f.params.iter().zip(
        parse::scan(src, f.line, header, false)
            .ok()?
            .into_iter()
            .skip(2),
    ) {
        locals.insert(name.as_str(), (ty, f.line, header, arg.split_once(':')?.0));
    }
    let mut code = f.code.iter();
    let mut op = None;
    for (j, text) in src.lines().enumerate().take(n).skip(f.line) {
        let t = parse::scan(src, j + 1, text, false).ok()?;
        if t.get(1) == Some(&"=") {
            let b = code.next()?;
            // The declaration is selectable but not in scope in its initializer.
            if j + 1 < n || i == 0 {
                locals.insert(&b.name, (&b.ty, j + 1, text, t[0]));
            }
            if j + 1 == n {
                op = Some(&b.op);
            }
        }
    }
    let token = tokens[i];
    let name = match (op, i) {
        (None, 1) if n == f.line => return function(&f.name),
        (None, _) if n == f.line => token.split_once(':')?.0,
        (None, 1) if tokens[0] == "ret" => token,
        (Some(_), 0) => token,
        (Some(Op::Call(target, _)), 3)
        | (Some(Op::Find(_, target)), 4)
        | (Some(Op::Fold(_, _, target)), 5) => return function(target),
        (Some(Op::Branch { yes, .. }), 4) => return function(yes),
        (Some(Op::Branch { no, .. }), 5) => return function(no),
        (Some(Op::Match { arms, .. }), 4..) if i - 4 < arms.len() => {
            return hit(token.split_once(':')?.1).then(|| function(&arms[i - 4].1))?;
        }
        (Some(Op::Make(..)), 4..) => token.split_once(':')?.1,
        (Some(Op::Make(..)), 3) | (Some(Op::Read(..) | Op::Take(..)), 4) => return None,
        (Some(_), 3..) => token,
        _ => return None,
    };
    if !hit(name) {
        return None;
    }
    let &(ty, line, row, decl) = locals.get(name)?;
    let ownership = match ty {
        Ty::BorrowedBuf | Ty::BorrowedTextBuf => "borrowed",
        Ty::Buf | Ty::TextBuf | Ty::Text | Ty::Record(_) => "owned",
        _ => "copy",
    };
    let moves: Vec<_> = f
        .moves
        .iter()
        .filter(|(v, _)| v.split('.').next() == Some(name))
        .collect();
    Some(
        json!({"definition":location(module,line,row,decl),"hover":{"name":name,"type":ty.name(),"ownership":ownership,"moves":moves}}),
    )
}
