use super::*;
pub mod editor;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

struct Import {
    target: usize,
    name: String,
    alias: String,
    line: usize,
    site: Value,
}
struct Library {
    identity: String,
    exports: BTreeMap<String, usize>,
}
struct Module {
    library: Option<Library>,
    path: String,
    source: String,
    header: usize,
    imports: Vec<Import>,
}
#[derive(Default)]
struct Loader {
    overlay: Option<String>,
    packages: BTreeMap<String, String>,
    seen: BTreeMap<PathBuf, Option<usize>>,
    modules: Vec<Module>,
    bytes: usize,
}

struct CachedModule {
    fingerprint: String,
    bodies: Arc<[Typed]>,
}

/// Body reuse and interface fingerprints from the last successful cached check.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProjectCacheStats {
    pub checked: Vec<String>,
    pub reused: Vec<String>,
    pub interfaces: BTreeMap<String, String>,
}

/// In-memory cache for repeated project checks. A failed check preserves the
/// last successful snapshot.
#[derive(Default)]
pub struct ProjectCache {
    modules: BTreeMap<String, CachedModule>,
    stats: ProjectCacheStats,
}

impl ProjectCache {
    pub fn check(&mut self, root: &str, entry: &str) -> Result<Program> {
        Loader::default().check_cached(root, entry, Some(self))
    }

    pub fn stats(&self) -> &ProjectCacheStats {
        &self.stats
    }
}

fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn diagnostic(path: &str, mut e: Value) -> Value {
    if !path.is_empty() && e.get("module").is_none() {
        e["module"] = json!(path);
        for key in ["span", "related"] {
            if e[key].is_object() {
                e[key]["module"] = json!(path);
            }
        }
    }
    e
}

fn io_error(e: std::io::Error) -> Value {
    error("E_IO", 0, e)
}

impl Loader {
    fn load(&mut self, root: &Path, file: &str) -> Result<usize> {
        if file
            .split('/')
            .any(|part| matches!(part, "" | "." | "..") || part.contains(['\\', ':']))
        {
            return Err(error("E_PATH", 0, file));
        }
        let path = root.join(file).canonicalize().map_err(io_error)?;
        let relative = path
            .strip_prefix(root)
            .map_err(|_| error("E_PATH", 0, file))?;
        let name = relative
            .to_str()
            .ok_or_else(|| error("E_UTF8", 0, file))?
            .replace(std::path::MAIN_SEPARATOR, "/");
        if let Some(index) = self.seen.get(&path) {
            return index.ok_or_else(|| error("E_MODULE_CYCLE", 0, file));
        }
        if self.seen.len() >= 64 {
            return Err(error("E_LIMIT", 0, "64 modules"));
        }
        if !path.is_file() {
            return Err(error("E_PATH", 0, file));
        }
        self.seen.insert(path.clone(), None);
        let bytes = if let Some(source) = self.overlay.take() {
            source.into_bytes()
        } else {
            let mut bytes = Vec::new();
            fs::File::open(&path)
                .map_err(io_error)?
                .take((MAX_SOURCE_BYTES - self.bytes + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(io_error)?;
            bytes
        };
        self.bytes += bytes.len();
        if self.bytes > MAX_SOURCE_BYTES {
            return Err(error("E_LIMIT", 0, "project exceeds 1 MiB"));
        }
        let source = String::from_utf8(bytes).map_err(|_| error("E_UTF8", 0, file))?;
        let mut library = None;
        let mut imports = Vec::new();
        let mut header = 0;
        for (i, line) in source.lines().enumerate() {
            let n = i + 1;
            let tokens = parse::scan(&source, n, line, false).map_err(|e| diagnostic(&name, e))?;
            if tokens.is_empty() {
                continue;
            }
            let bad = |token: &str, e| diagnostic(&name, located(&source, n, token, e));
            if tokens[0] == "library" {
                let invalid = || {
                    bad(
                        tokens.get(1).copied().unwrap_or(tokens[0]),
                        error("E_LIBRARY", n, "library NAME@VERSION EXPORT ..."),
                    )
                };
                let [_, identity, exports @ ..] = tokens.as_slice() else {
                    return Err(invalid());
                };
                let (package, version) = identity.split_once('@').ok_or_else(invalid)?;
                if header != 0
                    || exports.is_empty()
                    || parse::id(package, n).is_err()
                    || parse::id(version, n).is_err()
                {
                    return Err(invalid());
                }
                if let Some(previous) = self.packages.insert(package.into(), name.clone()) {
                    return Err(bad(
                        identity,
                        error(
                            "E_LIBRARY",
                            n,
                            format!("{package} already provided by {previous}"),
                        ),
                    ));
                }
                let mut public = BTreeMap::new();
                for item in exports {
                    let id =
                        parse::id(item, n).map_err(|_| bad(item, error("E_LIBRARY", n, item)))?;
                    if public.insert(id, n).is_some() {
                        return Err(bad(item, error("E_LIBRARY", n, item)));
                    }
                }
                library = Some(Library {
                    identity: identity.to_string(),
                    exports: public,
                });
                header = n;
                continue;
            }
            if tokens[0] != "import" {
                break;
            }
            let (file, pin, item, alias) = match tokens.as_slice() {
                ["import", file, item] => (*file, None, *item, *item),
                ["import", file, item, "as", alias] => (*file, None, *item, *alias),
                ["import", file, pin, item] => (*file, Some(*pin), *item, *item),
                ["import", file, pin, item, "as", alias] => (*file, Some(*pin), *item, *alias),
                _ => {
                    return Err(bad(
                        tokens[0],
                        error("E_IMPORT", n, "import FILE [NAME@VERSION] ITEM [as ALIAS]"),
                    ));
                }
            };
            let item_name = parse::id(item, n).map_err(|e| bad(item, e))?;
            let alias = parse::id(alias, n).map_err(|e| bad(alias, e))?;
            let target = self.load(root, file).map_err(|mut e| {
                if e.get("module").is_some() {
                    return e;
                }
                e["line"] = json!(n);
                bad(file, e)
            })?;
            let provider = self.modules[target].library.as_ref();
            if provider.map(|lib| lib.identity.as_str()) != pin {
                return Err(bad(pin.unwrap_or(file), error("E_LIBRARY", n, file)));
            }
            if provider.is_some_and(|lib| !lib.exports.contains_key(item)) {
                return Err(bad(item, error("E_IMPORT", n, item)));
            }
            imports.push(Import {
                target,
                name: item_name,
                alias,
                line: n,
                site: span(&source, n, item),
            });
            header = n;
        }
        let index = self.modules.len();
        self.modules.push(Module {
            library,
            path: name,
            source,
            header,
            imports,
        });
        self.seen.insert(path, Some(index));
        Ok(index)
    }
}

pub fn project(root: &str, entry: &str) -> Result<Program> {
    Ok(snapshot(root, entry)?.0)
}

pub(super) fn snapshot(root: &str, entry: &str) -> Result<(Program, BTreeMap<String, String>)> {
    let mut loader = Loader::default();
    let program = loader.check(root, entry)?;
    Ok((
        program,
        loader
            .modules
            .into_iter()
            .map(|m| (m.path, m.source))
            .collect(),
    ))
}

impl Loader {
    fn check(&mut self, root: &str, entry: &str) -> Result<Program> {
        self.check_cached(root, entry, None)
    }

    fn check_cached(
        &mut self,
        root: &str,
        entry: &str,
        cache: Option<&mut ProjectCache>,
    ) -> Result<Program> {
        let root = Path::new(root).canonicalize().map_err(io_error)?;

        self.load(&root, entry).map_err(|e| diagnostic(entry, e))?;
        verify(
            self.modules.iter().map(|m| {
                (
                    m.path.as_str(),
                    m.source.as_str(),
                    m.header,
                    m.imports.as_slice(),
                    m.library.as_ref(),
                )
            }),
            cache,
        )
    }
}
pub fn compile(src: &str) -> Result<Program> {
    verify(std::iter::once(("", src, 0, &[][..], None)), None)
}
fn symbol(index: usize, name: &str) -> String {
    format!("{index}_{name}")
}

fn portable(decl: &Func) -> bool {
    !decl
        .params
        .iter()
        .map(|p| &p.1)
        .chain([&decl.out])
        .any(|t| matches!(t, Ty::Record(_) | Ty::Enum(_)))
}

fn verify<'s>(
    modules: impl ExactSizeIterator<Item = (&'s str, &'s str, usize, &'s [Import], Option<&'s Library>)>,
    cache: Option<&mut ProjectCache>,
) -> Result<Program> {
    let mut digest = Sha256::new();
    let mut program = Program {
        revision: String::new(),
        callers: vec![],
        records: Records::new(),
        enums: Enums::new(),
        desktop: None,
        funcs: vec![],
        locations: BTreeMap::new(),
    };
    let mut sigs = BTreeMap::new();
    let mut parsed: Vec<Func> = Vec::new();
    let entry = modules.len() - 1;
    let mut pending = cache.as_ref().map(|_| ProjectCache::default());
    let mut interfaces = Vec::new();
    for (index, (path, src, header, imports, library)) in modules.enumerate() {
        if !path.is_empty() {
            if index == 0 {
                digest.update(b"\xffA0-project");
            }
            digest.update((path.len() as u64).to_le_bytes());
            digest.update(path);
            digest.update((src.len() as u64).to_le_bytes());
        }
        digest.update(src);
        let mut enums = Enums::new();
        let (records, mut local, desktop) =
            parse::parse(src, &mut enums, header, Some(&program), index == entry)
                .map_err(|e| diagnostic(path, e))?;
        if let Some(view) = desktop {
            check::desktop(view, &local, &records, &enums).map_err(|e| diagnostic(path, e))?;
            program.desktop = desktop;
        }
        let mut scope = BTreeMap::new();
        let start = parsed.len();
        for mut f in local.drain(..) {
            let name = f.name.clone();
            if index != entry {
                f.name = symbol(index, &name);
            }
            let sig = std::rc::Rc::new(check::Signature::new(&f, parsed.len()));
            if let Some(previous) = scope.insert(name.clone(), sig.clone()) {
                let first = &parsed[previous.index];
                let mut e = located(src, f.line, f.declaration, error("E_DUP_FN", f.line, name));
                e["related"] = span(src, first.line, first.declaration);
                return Err(diagnostic(path, e));
            }
            if !path.is_empty() {
                program.locations.insert(
                    f.name.clone(),
                    (path.to_owned(), name, span(src, f.line, f.declaration)),
                );
            }
            sigs.insert(f.name.clone(), sig);
            parsed.push(f);
        }
        if let Some(lib) = library {
            for (name, &line) in &lib.exports {
                let fail =
                    |code| diagnostic(path, located(src, line, name, error(code, line, name)));
                let sig = scope.get(name).ok_or_else(|| fail("E_IMPORT"))?;
                if !portable(&parsed[sig.index]) {
                    return Err(fail("E_IMPORT_TYPE"));
                }
            }
        }
        for import in imports {
            let fail = |code| {
                let mut e = error(code, import.line, &import.name);
                e["span"] = import.site.clone();
                diagnostic(path, e)
            };
            let sig = sigs
                .get(&symbol(import.target, &import.name))
                .ok_or_else(|| fail("E_IMPORT"))?;
            let decl: &Func = &parsed[sig.index];
            if !portable(decl) {
                return Err(fail("E_IMPORT_TYPE"));
            }
            if scope.insert(import.alias.clone(), sig.clone()).is_some() {
                return Err(fail("E_DUP_FN"));
            }
        }
        let body_key = pending.as_ref().map(|_| {
            let dependencies: Vec<_> = imports
                .iter()
                .map(|import| {
                    let signature = &scope[&import.alias];
                    json!([import.alias, signature.symbol, signature.types()])
                })
                .collect();
            fingerprint(
                json!([
                    fingerprint(src.as_bytes()),
                    index,
                    index == entry,
                    dependencies
                ])
                .to_string()
                .as_bytes(),
            )
        });
        let cached = body_key.as_ref().and_then(|key| {
            cache
                .as_ref()
                .and_then(|cache| cache.modules.get(path))
                .filter(|module| module.fingerprint == *key)
        });
        if let Some(module) = cached {
            program.funcs.extend_from_slice(&module.bodies);
        } else {
            for f in &parsed[start..] {
                let verified =
                    check::function(src, f, &scope, &records, &enums).map_err(|mut e| {
                        if e.get("span").is_none() {
                            e["span"] = Value::Null;
                        }
                        e["function"] = json!(f.declaration);
                        diagnostic(path, e)
                    })?;
                program.funcs.push(verified);
            }
        }
        if let (Some(pending), Some(key)) = (&mut pending, body_key) {
            let bodies = if let Some(module) = cached {
                pending.stats.reused.push(path.into());
                Arc::clone(&module.bodies)
            } else {
                pending.stats.checked.push(path.into());
                Arc::from(&program.funcs[start..])
            };
            pending.modules.insert(
                path.into(),
                CachedModule {
                    fingerprint: key,
                    bodies,
                },
            );
            let exports: BTreeMap<_, _> = parsed[start..]
                .iter()
                .filter(|f| portable(f))
                .map(|f| (&program.locations[&f.name].1, sigs[&f.name].index))
                .filter(|(name, _)| library.is_none_or(|lib| lib.exports.contains_key(*name)))
                .map(|(name, index)| (name.clone(), index))
                .collect();
            interfaces.push((path, library.map(|lib| lib.identity.as_str()), exports));
        }
        program.records.extend(records);
        program.enums.extend(enums);
    }
    program.revision = format!("{:x}", digest.finalize());
    program.callers = check::costs(&mut program.funcs, &parsed, &sigs).map_err(|mut e| {
        if let Some((path, name, _)) = e["function"]
            .as_str()
            .and_then(|n| program.locations.get(n))
        {
            e["function"] = json!(name);
            return diagnostic(path, e);
        }
        e
    })?;
    if let Some(desktop) = program.desktop {
        for name in ["view", "init", "update", "plan_edit"] {
            if name == "plan_edit" && desktop != Desktop::CheckedSumEdit {
                continue;
            }
            let f = program.entry_function(name)?;
            if name == "view" && !f.io.is_empty() {
                return Err(error("E_DESKTOP", f.line, "view must be pure"));
            }
        }
    }
    if let (Some(cache), Some(mut pending)) = (cache, pending) {
        for (path, library, exports) in interfaces {
            let api: Vec<_> = exports
                .into_iter()
                .map(|(name, index)| {
                    let f = &program.funcs[index];
                    let io: Vec<_> = f.io.iter().map(|cap| cap.name()).collect();
                    json!([name, sigs[&f.name].types(), f.steps, f.dynamic, f.depth, io])
                })
                .collect();
            pending.stats.interfaces.insert(
                path.into(),
                fingerprint(json!([library, api]).to_string().as_bytes()),
            );
        }
        *cache = pending;
    }
    Ok(program)
}
