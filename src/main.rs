#![forbid(unsafe_code)]
mod native;
use a0c::{MAX_JSON_BYTES, MAX_SOURCE_BYTES, MAX_VIEW_MANIFEST_BYTES, Result, compile, patch};
use serde_json::json;
use std::{
    env, fs,
    io::{self, Read, Write},
    process,
};

const HELP: &str = "a0c editor [--root DIR FILE] REV LINE UTF16 | editor-data --root DIR FILE load|save HANDLE | check FILE | view-check FILE VIEW.json | test FILE | fmt [--check] FILE | inspect FILE FN [--slice callers|callees --depth D --bytes B] | emit FILE | trace FILE FN [ARGS...] | batch FILE FN ROW [ROW...] | run FILE FN [ARGS...] | build FILE -o OUT | patch FILE EDIT.json [-o OUT] | contract [OP]\nProject commands accept --root DIR before FILE (check, view-check, test, inspect, emit, run, build, patch with -o NEW_DIR or --preview [--bytes B])";

fn read(path: &str) -> Result<String> {
    read_bounded(path, MAX_SOURCE_BYTES, "E_LIMIT")
}

fn read_bounded(path: &str, limit: usize, limit_code: &str) -> Result<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take((limit + 1) as u64).read_to_end(&mut bytes))
        .map_err(|e| json!({"code":"E_IO","path":path,"detail":e.to_string()}))?;
    if bytes.len() > limit {
        return Err(json!({"code":limit_code,"path":path,"bytes_limit":limit}));
    }
    String::from_utf8(bytes).map_err(|_| json!({"code":"E_UTF8","path":path}))
}
fn run() -> Result<String> {
    let mut a: Vec<_> = env::args_os()
        .skip(1)
        .map(|s| s.into_string().map_err(|_| json!({"code":"E_UTF8"})))
        .collect::<Result<_>>()?;
    let usage = || json!({"code":"E_USAGE","usage":HELP});
    let mut root = None;
    if matches!(
        a.first().map(String::as_str),
        Some(
            "editor"
                | "editor-data"
                | "check"
                | "view-check"
                | "test"
                | "inspect"
                | "batch"
                | "run"
                | "trace"
                | "emit"
                | "build"
                | "patch"
        )
    ) && a.get(1).is_some_and(|s| s == "--root")
        && a.len() >= 3
    {
        root = Some(a.remove(2));
        a.remove(1);
    }
    let load = |p: &str| match &root {
        Some(dir) => a0c::project(dir, p),
        None => compile(&read(p)?),
    };
    match a.as_slice() {
        [cmd, file, action, handle] if cmd == "editor-data" => {
            let root = root.as_deref().ok_or_else(
                || json!({"code":"E_CAPABILITY","detail":"editor-data requires a granted root"}),
            )?;
            let program = compile(&read(file)?)?;
            let storage = program.grant_editor_storage(std::path::Path::new(root))?;
            match action.as_str() {
                "load" => Ok(storage.load(handle)?.to_string()),
                "save" => {
                    native::supervise_cancellation()?;
                    let mut data = Vec::new();
                    io::stdin()
                        .take((MAX_JSON_BYTES + 1) as u64)
                        .read_to_end(&mut data)
                        .map_err(|e| json!({"code":"E_IO","detail":e.to_string()}))?;
                    if data.len() > MAX_JSON_BYTES {
                        return Err(json!({"code":"E_LIMIT","bytes_limit":MAX_JSON_BYTES}));
                    }
                    let raw = std::str::from_utf8(&data).map_err(|_| json!({"code":"E_UTF8"}))?;
                    storage.save(handle, raw, native::cancelled)?;
                    Ok(json!({"ok":true,"handle":handle}).to_string())
                }
                _ => Err(usage()),
            }
        }
        [cmd, args @ ..] if cmd == "editor" => {
            let (project, rev, line, col) = match (root.as_deref(), args) {
                (Some(dir), [file, r, l, c]) => (Some((dir, file.as_str())), r, l, c),
                (None, [r, l, c]) => (None, r, l, c),
                _ => return Err(usage()),
            };
            let number = |s: &str| s.parse::<u64>().map_err(|_| usage());
            let revision = number(rev)?;
            let pos = (number(line)?, number(col)?);
            let mut source = String::new();
            io::stdin()
                .take((MAX_SOURCE_BYTES + 1) as u64)
                .read_to_string(&mut source)
                .map_err(|e| json!({"code":"E_IO","detail":e.to_string()}))?;
            Ok(a0c::editor::query(project, source, revision, pos).to_string())
        }
        [cmd] if cmd == "--help" || cmd == "-h" => Ok(HELP.into()),
        [cmd] if cmd == "--version" => Ok(format!("a0c {}", env!("CARGO_PKG_VERSION"))),
        [cmd, rest @ ..] if cmd == "contract" && rest.len() <= 1 => {
            Ok(a0c::contract(rest.first().map(String::as_str))?.to_string())
        }
        [cmd, p] if cmd == "fmt" && p != "--check" => a0c::format_source(&read(p)?),
        [cmd, flag, p] if cmd == "fmt" && flag == "--check" => {
            let src = read(p)?;
            if a0c::format_source(&src)? != src {
                return Err(json!({"code":"E_FORMAT","path":p}));
            }
            Ok(json!({"formatted":true}).to_string())
        }
        [cmd, p] if cmd == "check" => Ok(load(p)?.summary().to_string()),
        [cmd, p, manifest] if cmd == "view-check" => {
            let program = load(p)?;
            let manifest = read_bounded(manifest, MAX_VIEW_MANIFEST_BYTES, "E_VIEW")?;
            Ok(program.check_view(&manifest)?.to_string())
        }
        [cmd, p] if cmd == "test" => native::test(&load(p)?, p),
        [cmd, p] if cmd == "emit" => Ok(load(p)?.rust()),
        [cmd, p, name] if cmd == "inspect" => Ok(load(p)?.inspect(name)?.to_string()),
        [cmd, p, name, slice, direction, d, depth, b, bytes]
            if cmd == "inspect" && slice == "--slice" && d == "--depth" && b == "--bytes" =>
        {
            let direction = match direction.as_str() {
                "callers" => a0c::Direction::Callers,
                "callees" => a0c::Direction::Callees,
                _ => return Err(usage()),
            };
            let depth = depth.parse().map_err(|_| usage())?;
            let bytes = bytes.parse().map_err(|_| usage())?;
            load(p)?.slice(name, direction, depth, bytes)
        }
        [cmd, p, name, rows @ ..] if cmd == "batch" && !rows.is_empty() => {
            native::batch(&load(p)?, name, rows)
        }
        [cmd, p, name, args @ ..] if cmd == "run" || cmd == "trace" => {
            native::run(&load(p)?, name, args, cmd == "trace")
        }
        [cmd, p, flag, out] if cmd == "build" && flag == "-o" => {
            let src = load(p)?.executable("main", &[])?;
            native::publish(out, &src, true)
        }
        [cmd, p, edit, opts @ ..] if cmd == "patch" => {
            let change = serde_json::from_str(&read(edit)?)
                .map_err(|e| json!({"code":"E_JSON","detail":e.to_string()}))?;
            if let Some(dir) = root {
                return match opts {
                    [flag, out] if flag == "-o" => native::snapshot(&dir, p, &change, Some(out), 0),
                    [flag] if flag == "--preview" => {
                        native::snapshot(&dir, p, &change, None, 65536)
                    }
                    [flag, b, n] if flag == "--preview" && b == "--bytes" => {
                        native::snapshot(&dir, p, &change, None, n.parse().map_err(|_| usage())?)
                    }
                    _ => Err(usage()),
                };
            }
            let candidate = patch(&read(p)?, &change)?;
            match opts {
                [] => Ok(candidate),
                [flag, out] if flag == "-o" => native::publish(out, &candidate, false),
                _ => Err(usage()),
            }
        }
        _ => Err(usage()),
    }
}
fn main() {
    match run() {
        Ok(mut output) => {
            if !output.ends_with('\n') {
                output.push('\n')
            }
            if let Err(e) = io::stdout().write_all(output.as_bytes()) {
                eprintln!("{}", json!({"code":"E_IO","detail":e.to_string()}));
                process::exit(1)
            }
        }
        Err(mut e) => {
            if e.get("span").is_none() {
                e["span"] = json!(null);
            }
            eprintln!("{e}");
            process::exit(1)
        }
    }
}
