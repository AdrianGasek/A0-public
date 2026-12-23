use a0c::Result;
use serde_json::{Value, json};
use std::{
    env, fs, io,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const OUTPUT_LIMIT: usize = 8 * 1024 * 1024;
static CANCELLED: AtomicBool = AtomicBool::new(false);

pub fn supervise_cancellation() -> Result<()> {
    ctrlc::set_handler(|| CANCELLED.store(true, Ordering::Relaxed))
        .map_err(|e| io_error(io::Error::other(e)))
}

pub fn cancelled() -> bool {
    CANCELLED.load(Ordering::Relaxed)
}

fn execute(mut cmd: Command, dir: &Path, seconds: u64) -> Result<Output> {
    let stdout = tempfile::tempfile().map_err(io_error)?;
    let stderr = tempfile::tempfile().map_err(io_error)?;
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .stdout(stdout.try_clone().map_err(io_error)?)
        .stderr(stderr.try_clone().map_err(io_error)?);
    let start = Instant::now();
    let (mut child, guard) = job_limits::Limits::new()
        .process_memory(4 * 1024 * 1024 * 1024)
        .spawn(&mut cmd)
        .map_err(io_error)?;
    let result = (|| loop {
        let status = child.try_wait().map_err(io_error)?;
        if CANCELLED.load(Ordering::Relaxed) {
            break Err(json!({"code":"E_CANCELLED"}));
        }
        if start.elapsed() >= Duration::from_secs(seconds)
            || stdout.metadata().map_err(io_error)?.len() > OUTPUT_LIMIT as u64
            || stderr.metadata().map_err(io_error)?.len() > OUTPUT_LIMIT as u64
        {
            break Err(json!({"code":"E_LIMIT"}));
        }
        if let Some(status) = status {
            break Ok(status);
        }
        thread::sleep(Duration::from_millis(10));
    })();
    // Closing the job terminates its descendants. Reap the direct child before cleanup.
    drop(guard);
    child.wait().map_err(io_error)?;
    let status = result?;
    let read = |mut file: fs::File| -> io::Result<Vec<u8>> {
        use std::io::Seek;
        file.rewind()?;
        let mut data = Vec::new();
        file.take(OUTPUT_LIMIT as u64).read_to_end(&mut data)?;
        Ok(data)
    };
    Ok(Output {
        status,
        stdout: read(stdout).map_err(io_error)?,
        stderr: read(stderr).map_err(io_error)?,
    })
}

fn io_error(e: io::Error) -> Value {
    let code = if e.kind() == io::ErrorKind::AlreadyExists {
        "E_EXISTS"
    } else {
        "E_HOST"
    };
    json!({"code":code,"detail":e.to_string()})
}
fn compile(code: &str, dir: &Path, optimize: bool) -> Result<PathBuf> {
    let dir = fs::canonicalize(dir).map_err(io_error)?;
    let source = dir.join("entry.rs");
    let bin = dir.join(format!("entry{}", env::consts::EXE_SUFFIX));
    fs::write(&source, code).map_err(io_error)?;
    supervise_cancellation()?;
    let rustc = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| p.join(format!("rustc{}", env::consts::EXE_SUFFIX)))
        .find(|p| p.is_file())
        .ok_or_else(
            || json!({"code":"E_HOST","detail":"rustc missing from absolute PATH entries"}),
        )?;
    let mut cmd = Command::new(rustc);
    let channel = include_str!("../rust-toolchain.toml")
        .lines()
        .find_map(|line| line.strip_prefix("channel = "))
        .expect("pinned Rust channel")
        .trim_matches('"');
    cmd.env("RUSTUP_TOOLCHAIN", channel);
    cmd.args(["--edition=2024", "-Funsafe-code", "-Coverflow-checks=yes"]);
    if optimize {
        cmd.arg("-O");
    }
    cmd.arg(source).arg("-o").arg(&bin);
    let work = tempfile::tempdir().map_err(io_error)?;
    let output = execute(cmd, work.path(), 60)?;
    if !output.status.success() {
        return Err(json!({"code":"E_BACKEND","detail":String::from_utf8_lossy(&output.stderr)}));
    }
    Ok(bin)
}

/// Stage on the destination filesystem, then create the final name atomically.
/// A pre-existing path, including a symlink, must never be replaced.
pub fn publish(path: &str, payload: &str, binary: bool) -> Result<String> {
    let target = Path::new(path);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if target.try_exists().map_err(io_error)? {
        return Err(json!({"code":"E_EXISTS","path":path}));
    }
    let dir = tempfile::Builder::new()
        .prefix(".a0-")
        .tempdir_in(parent)
        .map_err(io_error)?;
    let staged = if binary {
        compile(payload, dir.path(), true)?
    } else {
        let p = dir.path().join("candidate.a0");
        fs::write(&p, payload).map_err(io_error)?;
        p
    };
    if CANCELLED.load(Ordering::Relaxed) {
        return Err(json!({"code":"E_CANCELLED"}));
    }
    fs::hard_link(staged, target).map_err(io_error)?;
    Ok(json!({"ok":true,"path":path}).to_string())
}

/// Compiles trusted code for the host. There is no process sandbox.
pub fn run(program: &a0c::Program, name: &str, args: &[String], trace: bool) -> Result<String> {
    let code = program.native_entry(name, args, Some(trace))?;
    let dir = tempfile::tempdir().map_err(io_error)?;
    let bin = compile(&code, dir.path(), false)?;
    let out = execute(Command::new(bin), dir.path(), 10)?;
    report(program, out, trace).map(|v| v.to_string())
}

// The binary is scoped to one checked program, entry and rustc invocation.
// Only argument vectors vary, and no literal entry enters this path.
pub fn batch(program: &a0c::Program, name: &str, rows: &[String]) -> Result<String> {
    let mut start = Instant::now();
    let (code, arity) = program.batch_entry(name)?;
    let dir = tempfile::tempdir().map_err(io_error)?;
    let mut bin = None;
    let mut calls = Vec::new();
    let mut bytes = 0;
    for row in rows {
        let args: Vec<i64> =
            serde_json::from_str(row).map_err(|_| json!({"code":"E_ARG","expected":"i64[]"}))?;
        if args.len() != arity {
            return Err(json!({"code":"E_ARITY","expected":arity,"actual":args.len()}));
        }
        let reused = bin.is_some();
        let path = match &bin {
            Some(path) => path,
            None => bin.insert(compile(&code, dir.path(), false)?),
        };
        let mut cmd = Command::new(path);
        cmd.args(args.iter().map(i64::to_string));
        let out = execute(cmd, dir.path(), 10)?;
        bytes += out.stdout.len();
        if bytes > OUTPUT_LIMIT {
            return Err(json!({"code":"E_LIMIT"}));
        }
        let mut call = report(program, out, false)?;
        call["elapsed_us"] = json!(start.elapsed().as_micros());
        call["reused"] = json!(reused);
        calls.push(call);
        start = Instant::now();
    }
    Ok(json!({"ok":true,"calls":calls}).to_string())
}

fn report(program: &a0c::Program, out: Output, trace: bool) -> Result<Value> {
    let mut events = Vec::new();
    let mut frames = Vec::new();
    let mut truncated = false;
    for line in String::from_utf8_lossy(&out.stderr).lines() {
        if line == "truncated" {
            truncated = true;
            continue;
        }
        let mut words = line.split_whitespace();
        let kind = words.next();
        let mut indices = words.map(|s| s.parse().ok());
        if let (Some(Some(f)), Some(Some(i))) = (indices.next(), indices.next())
            && let Some(site) = program.runtime_site(f, i)
        {
            match kind {
                Some("event") => events.push(site),
                Some("frame") => frames.push(site),
                _ => {}
            }
        }
    }
    let mut result = decode(&out).map(|value| json!({"ok":true,"value":value}));
    let report = match &mut result {
        Ok(report) => report,
        Err(report) => {
            if let Some(site) = frames.first() {
                report["site"] = site.clone();
                report["frames"] = json!(frames);
            }
            report
        }
    };
    if trace {
        report["trace"] = json!({"events":events,"truncated":truncated});
    }
    result
}

fn invoke(cmd: Command, dir: &Path) -> Result<Value> {
    decode(&execute(cmd, dir, 10)?)
}

fn decode(out: &Output) -> Result<Value> {
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        let id = match text.lines().last().unwrap_or_default().trim() {
            "E_ARITH" => "E_ARITH",
            "E_LIMIT" => "E_LIMIT",
            "E_ALLOC" => "E_ALLOC",
            "E_BOUNDS" => "E_BOUNDS",
            _ => "E_RUNTIME",
        };
        return Err(json!({"code":id,"stage":"runtime"}));
    }
    serde_json::from_slice(&out.stdout)
        .map_err(|e| json!({"code":"E_BACKEND","detail":e.to_string()}))
}

pub fn test(program: &a0c::Program, path: &str) -> Result<String> {
    let total = program.tests().count();
    let mut failures = Vec::new();
    if total > 0 {
        let code = program.test_executable()?;
        let dir = tempfile::tempdir().map_err(io_error)?;
        let bin = compile(&code, dir.path(), false)?;
        for (index, (name, line)) in program.tests().enumerate() {
            let work = tempfile::tempdir().map_err(io_error)?;
            let mut cmd = Command::new(&bin);
            cmd.arg(index.to_string());
            let mut failure = match invoke(cmd, work.path()) {
                Ok(Value::Bool(true)) => continue,
                Ok(Value::Bool(false)) => json!({"code":"E_ASSERT"}),
                Ok(_) => return Err(json!({"code":"E_BACKEND"})),
                Err(e) if e["stage"] == "runtime" || e["code"] == "E_LIMIT" => e,
                Err(e) => return Err(e),
            };
            failure["function"] = json!(name);
            failure["line"] = json!(line);
            failure["path"] = json!(path);
            failures.push(failure);
        }
    }
    let mut summary = json!({"total":total,"passed":total-failures.len(),"failed":failures.len(),"failures":failures});
    if failures.is_empty() {
        Ok(summary.to_string())
    } else {
        summary["code"] = json!("E_TEST");
        Err(summary)
    }
}

pub fn snapshot(
    root: &str,
    entry: &str,
    batch: &Value,
    output: Option<&str>,
    bytes: usize,
) -> Result<String> {
    let out = output.unwrap_or_default();
    let target = Path::new(out);
    if output.is_some() && target.try_exists().map_err(io_error)? {
        return Err(json!({"code":"E_EXISTS","path":out}));
    }
    let (before, files) = a0c::prepare_project(root, entry, batch)?;
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = if output.is_some() {
        tempfile::tempdir_in(parent)
    } else {
        tempfile::tempdir()
    }
    .map_err(io_error)?;
    for (name, src) in files {
        let path = stage.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).map_err(io_error)?;
        fs::File::create_new(path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, src.as_bytes()))
            .map_err(io_error)?;
    }
    let candidate = a0c::project(
        stage
            .path()
            .to_str()
            .ok_or_else(|| json!({"code":"E_UTF8"}))?,
        entry,
    )?;
    if CANCELLED.load(Ordering::Relaxed) {
        return Err(json!({"code":"E_CANCELLED"}));
    }
    if output.is_none() {
        return before.preview(&candidate, bytes);
    }
    publish_directory(stage.path(), target).map_err(io_error)?;
    drop(stage.keep());
    Ok(json!({"ok":true,"path":out}).to_string())
}

#[cfg(windows)]
fn publish_directory(from: &Path, to: &Path) -> io::Result<()> {
    // Windows directory rename fails if the destination already exists.
    fs::rename(from, to)
}
#[cfg(any(target_os = "linux", target_vendor = "apple", target_os = "android"))]
fn publish_directory(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}
#[cfg(not(any(
    windows,
    target_os = "linux",
    target_vendor = "apple",
    target_os = "android"
)))]
fn publish_directory(_from: &Path, _to: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}
