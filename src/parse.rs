use super::*;
pub(super) fn id(s: &str, n: usize) -> Result<String> {
    let mut bytes = s.bytes();
    if s.len() > 64
        || !bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        || !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        || matches!(s, "true" | "false")
    {
        return Err(error("E_ID", n, s));
    }
    Ok(s.into())
}
pub(super) fn ty(src: &str, s: &str, n: usize, records: &Records, enums: &Enums) -> Result<Ty> {
    match s {
        "i64" => Ok(Ty::Int),
        "option<i64>" => Ok(Ty::Optional),
        "result<i64>" => Ok(Ty::Outcome),
        "bool" => Ok(Ty::Bool),
        "buf" => Ok(Ty::Buf),
        "buf<text>" => Ok(Ty::TextBuf),
        _ if enums.contains_key(s) => Ok(Ty::Enum(s.into())),
        _ if records.contains_key(s) => Ok(Ty::Record(s.into())),
        "text" => Ok(Ty::Text),
        _ => Err(located(src, n, s, error("E_TYPE_NAME", n, s))),
    }
}
// Keep field:"quoted value" together and retain source slices for diagnostics.
pub(super) fn scan<'a>(src: &str, n: usize, line: &'a str, edit: bool) -> Result<Vec<&'a str>> {
    scan_line(src, n, line, edit).map(|(tokens, _)| tokens)
}

fn scan_line<'a>(
    src: &str,
    n: usize,
    line: &'a str,
    edit: bool,
) -> Result<(Vec<&'a str>, &'a str)> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut chars = line.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => {
                let mut closed = false;
                while let Some((_, ch)) = chars.next() {
                    match ch {
                        '\\' => {
                            chars.next();
                        }
                        '"' => {
                            closed = true;
                            break;
                        }
                        _ => {}
                    }
                }
                if !closed {
                    return Err(located(
                        src,
                        n,
                        &line[i..],
                        error("E_TEXT", n, "unterminated string"),
                    ));
                }
            }
            '#' | '=' if edit => return Err(error("E_EDIT", 0, "one RHS only")),
            '#' => {
                if start < i {
                    tokens.push(&line[start..i]);
                }
                return Ok((tokens, &line[i..]));
            }
            c if c.is_whitespace() => {
                if start < i {
                    tokens.push(&line[start..i]);
                }
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    if start < line.len() {
        tokens.push(&line[start..]);
    }
    Ok((tokens, ""))
}

/// Format a checked standalone program using the original token and comment slices.
pub fn format_source(src: &str) -> Result<String> {
    compile(src)?;
    let mut output = String::with_capacity(src.len());
    let mut body = false;
    for (i, line) in src.lines().enumerate() {
        let (tokens, comment) = scan_line(src, i + 1, line, false)?;
        if tokens == ["end"] {
            body = false;
        }
        if body && (!tokens.is_empty() || !comment.is_empty()) {
            output.push_str("  ");
        }
        output.push_str(&tokens.join(" "));
        if !tokens.is_empty() && !comment.is_empty() {
            output.push(' ');
        }
        output.push_str(comment);
        // Keep a literal trailing CR separate from the terminator consumed by lines().
        if comment.ends_with('\r') {
            output.push('\r');
        }
        output.push('\n');
        if !body && tokens.first() == Some(&"fn") {
            body = true;
        }
    }
    if output.len() > MAX_SOURCE_BYTES {
        return Err(error("E_LIMIT", 0, "formatted source exceeds byte limit"));
    }
    Ok(output)
}
pub(super) fn parse<'a>(
    src: &'a str,
    enums: &mut Enums,
    header: usize,
    previous: Option<&Program>,
    entry: bool,
) -> Result<(Records, Vec<Func<'a>>, Option<Desktop>)> {
    if src.len() > MAX_SOURCE_BYTES {
        return Err(error("E_LIMIT", 0, "source exceeds 1 MiB"));
    }
    let declared = |name: &str| {
        previous.is_some_and(|p| p.records.contains_key(name) || p.enums.contains_key(name))
    };
    let mut desktop = None;
    let mut records = Records::new();
    let mut funcs = Vec::new();
    let mut lines = src.lines().enumerate().skip(header).filter_map(|(i, l)| {
        match scan(src, i + 1, l, false) {
            Ok(t) if t.is_empty() => None,
            result => Some(result.map(|tokens| (i + 1, tokens))),
        }
    });
    while let Some((line, h)) = lines.next().transpose()? {
        if let ["desktop", args @ ..] = h.as_slice() {
            if !entry {
                return Err(located(
                    src,
                    line,
                    h[0],
                    error("E_IMPORT", line, "desktop requires entry"),
                ));
            }
            if desktop.is_some() || !enums.is_empty() || !records.is_empty() || !funcs.is_empty() {
                return Err(error("E_DESKTOP", line, "desktop must come first"));
            }
            desktop = Some(match args {
                ["meter", "reset", "remove", "add"] => Desktop::Meter,
                ["list", "select", "edit", "undo"] => Desktop::List,
                ["list", "select", "edit", "undo", "checked_sum_edit"] => Desktop::CheckedSumEdit,
                ["meter" | "list", ..] => {
                    return Err(error("E_ACTION", line, "invalid desktop actions"));
                }
                _ => return Err(error("E_DESKTOP", line, "unknown view")),
            });
            continue;
        }
        if let ["enum", name, variants @ ..] = h.as_slice() {
            if !funcs.is_empty() || variants.is_empty() {
                return Err(error(
                    "E_SIGNATURE",
                    line,
                    "declare nonempty enums before functions",
                ));
            }
            let name = id(name, line)?;
            if declared(&name)
                || !matches!(ty(src, h[1], line, &records, enums), Err(_) | Ok(Ty::Text))
            {
                return Err(located(src, line, h[1], error("E_DUP", line, name)));
            }
            let mut values = BTreeMap::new();
            let mut codes = BTreeSet::new();
            for token in variants {
                let bad = || located(src, line, token, error("E_ACTION", line, token));
                let (v, code) = token.split_once(':').ok_or_else(bad)?;
                let code = code.parse::<i64>().map_err(|_| bad())?;
                if !codes.insert(code) || values.insert(id(v, line)?, code).is_some() {
                    return Err(located(src, line, token, error("E_DUP", line, token)));
                }
            }
            enums.insert(name, values);
            continue;
        }
        if let ["record", name, fields @ ..] = h.as_slice() {
            if !funcs.is_empty() {
                return Err(error(
                    "E_SIGNATURE",
                    line,
                    "declare records before functions",
                ));
            }
            let name = id(name, line)?;
            if declared(&name)
                || !matches!(ty(src, h[1], line, &records, enums), Err(_) | Ok(Ty::Text))
            {
                return Err(located(src, line, h[1], error("E_DUP", line, name)));
            }
            if fields.is_empty() {
                return Err(error("E_FIELD", line, name));
            }
            let mut types = BTreeMap::new();
            for field in fields {
                let (key, kind) = field
                    .split_once(':')
                    .ok_or_else(|| error("E_FIELD", line, field))?;
                let kind = ty(src, kind, line, &Records::new(), &Enums::new())?;
                if types.insert(id(key, line)?, kind).is_some() {
                    return Err(error("E_FIELD", line, key));
                }
            }
            records.insert(name, types);
            continue;
        }
        let ["fn", name, args @ .., "->", out] = h.as_slice() else {
            return Err(error("E_SIGNATURE", line, "fn name arg:type ... -> type"));
        };
        let name = id(name, line)?;
        let declaration = h[1];
        let out = ty(src, out, line, &records, enums)?;
        let mut params = Vec::new();
        for arg in args {
            let (n, t) = arg
                .split_once(':')
                .ok_or_else(|| error("E_PARAM", line, arg))?;
            params.push((
                id(n, line)?,
                match t {
                    "&buf" => Ty::BorrowedBuf,
                    "&buf<text>" => Ty::BorrowedTextBuf,
                    _ => ty(src, t, line, &records, enums)?,
                },
            ))
        }
        let mut code = Vec::new();
        let ret = loop {
            let (n, t) = lines
                .next()
                .transpose()?
                .ok_or_else(|| error("E_RETURN", line, &name))?;
            match t.as_slice() {
                ["ret", s] => break (n, *s),
                [v, "=", _, ..] => {
                    let rhs = t[2..].to_vec();
                    code.push(Inst {
                        line: n,
                        name: id(v, n)?,
                        rhs,
                    })
                }
                _ => return Err(error("E_SYNTAX", n, "expected binding or ret")),
            }
        };
        if !matches!(lines.next().transpose()?,Some((_,v)) if v==["end"]) {
            return Err(error("E_END", ret.0, &name));
        }
        funcs.push(Func {
            declaration,
            line,
            name,
            params,
            out,
            code,
            ret,
        });
    }
    if funcs.is_empty() {
        return Err(error("E_EMPTY", 0, "no functions"));
    }
    Ok((records, funcs, desktop))
}
