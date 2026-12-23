//! Removes secrets from text before it leaves the machine. Command lines
//! carry passwords, tokens and keys more often than they should
//! (`--password=…`, `-phunter2`, `https://user:pass@host`, `Authorization: Bearer …`),
//! and paths carry the Windows account name.
//!
//! Best effort, by shape: it cannot know every secret, so the consent text
//! says command lines are sent and offers to leave them out entirely.

const MASK: &str = "[redacted]";

/// Key names whose value is a secret, compared without `-`, `_`, `.` and
/// case, when the name contains one of these…
const SECRET_PARTS: [&str; 13] = [
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "apikey",
    "accesskey",
    "privatekey",
    "credential",
    "auth",
    "cookie",
    "session",
    "connectionstring",
];
/// …or is exactly one of these.
const SECRET_NAMES: [&str; 6] = ["pass", "pw", "key", "sig", "sas", "p"];

/// Prefixes of well-known API keys and tokens.
const TOKEN_PREFIXES: [&str; 16] = [
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xapp-",
    "npm_",
    "hf_",
];

fn is_secret_name(name: &str) -> bool {
    let key: String = name
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | '.'))
        .flat_map(char::to_lowercase)
        .collect();
    !key.is_empty()
        && (SECRET_NAMES.contains(&key.as_str()) || SECRET_PARTS.iter().any(|p| key.contains(p)))
}

/// Characters of a `name` before `=`.
fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// Where a value after `=` ends inside one token.
fn value_end(c: char) -> bool {
    matches!(c, '&' | ';' | ',' | '"' | '\'')
}

/// What [`redact`] does, with the account name to hide given explicitly.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    /// Replaced by `<user>` wherever it appears (3 characters or more).
    pub user_name: Option<String>,
}

impl Redactor {
    /// Hides the current Windows account (`%USERNAME%`) too.
    pub fn for_current_user() -> Self {
        Self {
            user_name: std::env::var("USERNAME").ok(),
        }
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut pending = Pending::Nothing;
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            pending = redact_line(&assignments(line), pending, &mut out);
        }
        self.hide_user(&out)
    }

    fn hide_user(&self, text: &str) -> String {
        let mut text = user_profile_paths(text);
        if let Some(name) = self.user_name.as_deref().filter(|n| n.chars().count() >= 3) {
            text = replace_ignore_case(&text, name, "<user>");
        }
        text
    }
}

/// `redact` with the current account hidden.
pub fn redact(text: &str) -> String {
    Redactor::for_current_user().redact(text)
}

/// What the argument before this one says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Nothing,
    /// The value of a secret flag (`--password hunter2`, `Bearer abc`).
    Secret,
    /// The value of a user flag, secret when it is `user:password`.
    Login,
}

/// Programs whose short flags carry a password in a way of their own.
#[derive(Debug, Clone, Copy, Default)]
struct Program {
    /// Flags with the password attached (`-phunter2`); case matters.
    attached: &'static [&'static str],
    /// Flags with the password in the next argument.
    separate: &'static [&'static str],
    curl: bool,
}

/// The [`Program`] that `token`, a path or a bare name, starts.
fn program(token: &str) -> Option<Program> {
    let name = token.trim_matches(['"', '\'']).to_ascii_lowercase();
    let name = name.rsplit(['\\', '/']).next()?;
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let (attached, separate): (&'static [_], &'static [_]) = match name {
        "7z" | "7za" | "7zr" | "7zg" | "rar" | "unrar" | "winrar" => (&["-p", "-hp"], &[]),
        "sshpass" => (&["-p"], &[]),
        "sqlcmd" | "osql" | "isql" | "bcp" => (&["-P"], &[]),
        "redis-cli" => (&[], &["-a"]),
        "schtasks" => (&[], &["/rp"]),
        "curl" => (&[], &[]),
        _ if name.starts_with("mysql") || name.starts_with("mariadb") => (&["-p"], &[]),
        _ => return None,
    };
    Some(Program {
        attached,
        separate,
        curl: name == "curl",
    })
}

/// Masks one line, argument by argument, into `out`; `pending` comes from
/// the line before and the result goes to the next one.
fn redact_line(line: &str, mut pending: Pending, out: &mut String) -> Pending {
    let mut known = Program::default();
    // Whether `pos` is inside double quotes.
    let mut inside = false;
    let mut pos = 0;
    while pos < line.len() {
        let rest = &line[pos..];
        let start = pos + (rest.len() - rest.trim_start().len());
        out.push_str(&line[pos..start]);
        let rest = &line[start..];
        if rest.is_empty() {
            break;
        }
        let token = &rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())];
        if pending != Pending::Nothing && !token.starts_with('-') {
            let end = arg_end(line, start, inside);
            if end > start && (pending == Pending::Secret || is_login(&line[start..end], known)) {
                out.push_str(MASK);
                pending = Pending::Nothing;
                pos = end;
                continue;
            }
        }
        if let Some((value, end)) = attached_password(line, start, token, inside, known) {
            out.push_str(&line[start..value]);
            out.push_str(MASK);
            // `-password2 hunter2` reads both ways: hide the next one too.
            pending = secret_flag(token, known);
            pos = end;
            // The quote before the flag is copied, its closing one is not yet.
            inside ^= token.starts_with('"');
            continue;
        }
        known = program(token).unwrap_or(known);
        let (masked, next) = token_redacted(token, known);
        out.push_str(&masked);
        pending = next;
        inside ^= unescaped_quotes(token) % 2 == 1;
        pos = start + token.len();
    }
    pending
}

fn unescaped_quotes(s: &str) -> usize {
    s.match_indices('"')
        .filter(|&(at, _)| !escaped(s, at))
        .count()
}

/// Whether the quote at `at` has an odd number of backslashes before it.
fn escaped(s: &str, at: usize) -> bool {
    let before = &s[..at];
    (before.len() - before.trim_end_matches('\\').len()) % 2 == 1
}

fn ends_arg(rest: &str) -> bool {
    rest.chars().next().is_none_or(char::is_whitespace)
}

/// The opening quote `s` starts with: `"`, `'` or `\"` (inside another
/// quoted argument).
fn opening_quote(s: &str) -> Option<&'static str> {
    ["\"", "'", "\\\""].into_iter().find(|q| s.starts_with(q))
}

/// Where the text quoted with `quote` and starting at `from` ends.
fn closing_quote(line: &str, from: usize, quote: &str) -> Option<usize> {
    let mut at = from;
    while let Some(found) = line[at..].find(quote) {
        let close = at + found;
        let after = &line[close + quote.len()..];
        at = close + quote.len();
        match quote {
            "\"" if escaped(&line[from..], close - from) => {}
            // A doubled quote is a literal one, unless the argument ends there.
            "\"" | "'" if after.starts_with(quote) && !ends_arg(&after[quote.len()..]) => {
                at += quote.len();
            }
            // An apostrophe inside a word.
            "'" if after.starts_with(char::is_alphanumeric) => {}
            _ => return Some(close),
        }
    }
    None
}

/// Where the argument starting at `start` ends, its quoted spaces included.
/// `inside`: `start` is already inside double quotes, whose closing quote
/// ends the argument. An unclosed quote runs to the end of the line.
fn arg_end(line: &str, start: usize, inside: bool) -> usize {
    let mut at = start;
    if let Some(quote) = opening_quote(&line[start..]) {
        let from = start + quote.len();
        if inside && quote == "\"" && ends_arg(&line[from..]) {
            return start;
        }
        match closing_quote(line, from, quote) {
            Some(close) => at = close + quote.len(),
            // Not a quote to Windows: an ordinary character.
            None if quote == "'" => {}
            None => return line.len(),
        }
    }
    while let Some(c) = line[at..].chars().next() {
        if c.is_whitespace() {
            break;
        }
        if c == '"' && inside {
            // The backslash of `\"` belongs to the quote.
            return at - usize::from(at > start && escaped(&line[start..], at - start));
        }
        at += c.len_utf8();
        if c == '"' && !escaped(&line[start..], at - 1 - start) {
            match closing_quote(line, at, "\"") {
                Some(close) => at = close + 1,
                None => return line.len(),
            }
        }
    }
    at
}

/// Words that start with `p`, without it: `-port8080` is not a password.
const P_WORDS: [&str; 12] = [
    "arent", "ath", "id", "ipe", "latform", "lugin", "ort", "ref", "rocess", "rofile", "roject",
    "roxy",
];

/// A password attached to its flag (`/pwd:hunter2`, `-phunter2`, `curl -ubob:hunter2`):
/// where it starts and ends.
fn attached_password(
    line: &str,
    start: usize,
    token: &str,
    inside: bool,
    known: Program,
) -> Option<(usize, usize)> {
    let quote = opening_quote(token).unwrap_or("");
    let arg = &token[quote.len()..];
    // `"-pmy secret"` ends at its closing quote, `-p"my secret"` after it.
    let end_from = |value: usize| {
        if quote.is_empty() {
            arg_end(line, value, inside)
        } else {
            closing_quote(line, value, quote).unwrap_or(line.len())
        }
    };
    let value_at = |flag: &str| start + quote.len() + flag.len();

    // `/password:hunter2` (Windows) and `-Password:hunter2` (PowerShell), but
    // not MSBuild's `-p:Name=value`.
    if let Some((name, _)) = arg.split_once(':')
        && let Some(bare) = name.strip_prefix(['/', '-'])
        && bare.chars().all(name_char)
        && is_secret_name(bare)
        && name != "-p"
    {
        let value = value_at(name) + 1;
        let end = end_from(value);
        return (end > value).then_some((value, end));
    }
    for flag in known.attached {
        if arg.starts_with(flag) {
            let value = value_at(flag);
            let end = end_from(value);
            return (end > value).then_some((value, end));
        }
    }
    if known.curl && arg.starts_with('-') && !arg.starts_with("--") {
        // Flags without a value may come first: `-sSu bob:hunter2`.
        let flags = &arg[..arg.find(['u', 'U'])? + 1];
        if !flags[1..flags.len() - 1]
            .chars()
            .all(|c| "0123456#aBfgGiIjJklLnNOqRsSvZ".contains(c))
        {
            return None;
        }
        let value = value_at(flags);
        let end = end_from(value);
        return is_login(&line[value..end], known).then_some((value, end));
    }
    // Another program: only what looks like a password.
    let rest = arg.strip_prefix("-p")?;
    let value = value_at("-p");
    let end = end_from(value);
    let text = &line[value..end];
    let looks_secret = opening_quote(rest).is_some()
        || (text.contains(|c: char| c.is_ascii_digit())
            && text.contains(char::is_alphabetic)
            && !P_WORDS.iter().any(|w| text.starts_with(w)));
    (end > value && looks_secret && !text.starts_with([':', '=']) && !text.contains(['\\', '/']))
        .then_some((value, end))
}

/// `user:password`, as `-u` takes it. Not a drive path (`python -u C:\x.py`),
/// a URL or numbers (`docker run -u 1000:1000`).
fn is_login(value: &str, known: Program) -> bool {
    let value = value.trim_start_matches(['"', '\'', '\\']);
    let Some((user, password)) = value.split_once(':') else {
        return false;
    };
    known.curl
        || !(password.starts_with("//")
            || (user.len() == 1 && password.starts_with(['\\', '/']))
            || value
                .trim_end_matches(['"', '\'', '\\'])
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, ':' | '.')))
}

/// What a flag without its value (`--password`, `-u`, `Bearer`) says about
/// the next argument.
fn secret_flag(token: &str, known: Program) -> Pending {
    let bare = token.trim_matches(|c| matches!(c, '"' | '\'' | '\\'));
    let flag = bare.trim_start_matches(['-', '/']);
    if (bare.len() != flag.len() && !flag.contains(['=', ':']) && is_secret_name(flag))
        || known.separate.iter().any(|f| bare.eq_ignore_ascii_case(f))
        || bare.eq_ignore_ascii_case("bearer")
        || bare.eq_ignore_ascii_case("basic")
    {
        return Pending::Secret;
    }
    let curl_user = known.curl && !bare.starts_with("--") && bare.ends_with(['u', 'U']);
    if matches!(bare, "-u" | "-U" | "--user" | "--proxy-user")
        || (curl_user && bare.starts_with('-'))
    {
        return Pending::Login;
    }
    Pending::Nothing
}

/// One whitespace-free token, masked; and what it says about the next one.
fn token_redacted(token: &str, known: Program) -> (String, Pending) {
    let next = secret_flag(token, known);
    if next != Pending::Nothing {
        return (token.to_owned(), next);
    }
    let bare = token.trim_matches(|c| c == '"' || c == '\'');
    if looks_like_token(bare) {
        return (token.replacen(bare, MASK, 1), next);
    }
    (url_credentials(token), next)
}

/// `scheme://user:pass@host` without the user and password.
fn url_credentials(token: &str) -> String {
    let mut out = String::new();
    let mut rest = token;
    while let Some(at) = rest.find("://") {
        let start = at + 3;
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if let Some(user_end) = rest[..authority_end].rfind('@') {
            out.push_str(MASK);
            rest = &rest[user_end..];
        }
    }
    out.push_str(rest);
    out
}

/// `name=value` pairs of one line (also inside query strings) with secret
/// names masked.
fn assignments(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut copied = 0;
    let mut inside = false;
    let mut seen = 0;
    while let Some(found) = line[seen..].find('=') {
        let equals = seen + found;
        inside ^= unescaped_quotes(&line[seen..equals]) % 2 == 1;
        seen = equals + 1;
        let name_at = line[copied..equals].trim_end_matches(name_char).len() + copied;
        if !is_secret_name(&line[name_at..equals]) {
            continue;
        }
        let (from, end) = assigned_value(line, name_at, seen, inside);
        if end > from {
            out.push_str(&line[copied..from]);
            out.push_str(MASK);
            inside ^= unescaped_quotes(&line[seen..end]) % 2 == 1;
            copied = end;
            seen = end;
        }
    }
    out.push_str(&line[copied..]);
    out
}

/// Where the secret value at `value`, of the name at `name_at`, starts and
/// ends without its quotes.
fn assigned_value(line: &str, name_at: usize, value: usize, inside: bool) -> (usize, usize) {
    let rest = &line[value..];
    // A quoted value (`name="v"`) runs to its closing quote.
    if let Some(quote) = opening_quote(rest)
        && !(inside && quote == "\"" && ends_arg(&rest[1..]))
    {
        let from = value + quote.len();
        match closing_quote(line, from, quote) {
            Some(close) => return (from, close),
            None if quote == "'" => {}
            None => return (from, line.len()),
        }
    }
    let before = &line[..name_at];
    let slash = before.strip_suffix('/').filter(|b| {
        b.chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || matches!(c, '"' | '\''))
    });
    let before = slash.unwrap_or(before);
    let flag = slash.is_some() || line[name_at..].starts_with('-');
    // The quote that opens the whole argument: `"--password=my secret"`.
    let quote = ["\\\"", "\"", "'"]
        .into_iter()
        .find(|q| before.ends_with(q));
    let end = match quote {
        Some(quote) => closing_quote(line, value, quote).unwrap_or(line.len()),
        None if flag => arg_end(line, value, inside),
        // One field of a quoted connection string; it may hold spaces.
        None if inside && before.trim_end().ends_with(';') => {
            closing_quote(line, value, "\"").unwrap_or(line.len())
        }
        None => {
            let end = rest
                .find(|c: char| c.is_whitespace() || value_end(c))
                .unwrap_or(rest.len());
            return (value, value + end);
        }
    };
    let field = &line[value..end];
    let end = if flag {
        end
    } else {
        value + field.find([';', '&']).unwrap_or(field.len())
    };
    (value, end)
}

/// A well-known key or token, a JWT, or a long opaque string.
fn looks_like_token(s: &str) -> bool {
    let s = s.trim_end_matches([',', ';', ')']);
    if TOKEN_PREFIXES
        .iter()
        .any(|p| s.starts_with(p) && s.len() >= p.len() + 12)
    {
        return true;
    }
    let upper_alnum = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    if (s.starts_with("AKIA") || s.starts_with("ASIA")) && s.len() == 20 && upper_alnum(s) {
        return true;
    }
    if s.starts_with("AIza") && s.len() >= 35 {
        return true;
    }
    if s.starts_with("eyJ") && s.matches('.').count() == 2 && s.len() >= 30 {
        return true;
    }
    // Long opaque blobs: letters and digits mixed, no path or name shape.
    s.len() >= 40
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=' | b'_' | b'-'))
        && s.bytes().any(|b| b.is_ascii_digit())
        && s.bytes().any(|b| b.is_ascii_alphabetic())
        && !s.starts_with('-')
        && !s.starts_with('/')
        && !is_guid(s)
}

fn is_guid(s: &str) -> bool {
    let parts: Vec<&str> = s.trim_matches(['{', '}']).split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(p, n)| p.len() == n && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// `…\Users\<name>\…` with the account folder hidden (not Public / Default).
fn user_profile_paths(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut from = 0;
    while let Some(found) = lower[from..].find("\\users\\") {
        let start = from + found + "\\users\\".len();
        let end = lower[start..]
            .find(['\\', '"', '\'', ' ', '\n'])
            .map_or(lower.len(), |e| start + e);
        let name = &lower[start..end];
        let keep = name.is_empty()
            || matches!(
                name,
                "public" | "default" | "all users" | "default user" | "<user>"
            );
        if !keep && end < lower.len() && text.as_bytes()[end] == b'\\' {
            out.push_str(&text[copied..start]);
            out.push_str("<user>");
            copied = end;
        }
        from = end.max(start);
    }
    out.push_str(&text[copied..]);
    out
}

fn replace_ignore_case(text: &str, needle: &str, with: &str) -> String {
    let needle_lower = needle.to_lowercase();
    if needle_lower.is_empty() {
        return text.to_owned();
    }
    let mut lower = String::with_capacity(text.len());
    let mut map: Vec<(usize, usize)> = Vec::with_capacity(text.len() + 1);
    for (orig_pos, ch) in text.char_indices() {
        map.push((lower.len(), orig_pos));
        for lc in ch.to_lowercase() {
            lower.push(lc);
        }
    }
    map.push((lower.len(), text.len()));

    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (l_start, _) in lower.match_indices(&needle_lower) {
        let l_end = l_start + needle_lower.len();
        let (Ok(i_start), Ok(i_end)) = (
            map.binary_search_by_key(&l_start, |&(l, _)| l),
            map.binary_search_by_key(&l_end, |&(l, _)| l),
        ) else {
            continue;
        };
        let orig_start = map[i_start].1;
        let orig_end = map[i_end].1;
        if orig_start < copied {
            continue;
        }
        out.push_str(&text[copied..orig_start]);
        out.push_str(with);
        copied = orig_end;
    }
    out.push_str(&text[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(text: &str) -> String {
        Redactor {
            user_name: Some("ersin".into()),
        }
        .redact(text)
    }

    #[test]
    fn masks_secret_assignments_and_flags() {
        assert_eq!(
            r("app.exe --password=hunter2 --port=80"),
            "app.exe --password=[redacted] --port=80"
        );
        assert_eq!(
            r("app.exe --api-key abc123 -v"),
            "app.exe --api-key [redacted] -v"
        );
        assert_eq!(r("tool /pwd:s3cret /quiet"), "tool /pwd:[redacted] /quiet");
        assert_eq!(r("x \"--token=abc def\""), "x \"--token=[redacted]\"");
        assert_eq!(
            r("curl -H Authorization: Bearer abc.def.ghi"),
            "curl -H Authorization: Bearer [redacted]"
        );
        // A flag followed by another flag has no value to hide.
        assert_eq!(r("svc --password --verbose"), "svc --password --verbose");
    }

    #[test]
    fn masks_quoted_assignment_values() {
        assert_eq!(
            r("app.exe --password=\"hunter2\" --port=80"),
            "app.exe --password=\"[redacted]\" --port=80"
        );
        assert_eq!(
            r("db Server=x;Password='p;4ss';Database=d"),
            "db Server=x;Password='[redacted]';Database=d"
        );
        assert_eq!(r("app --token=\"\" -v"), "app --token=\"\" -v");
    }

    #[test]
    fn masks_every_word_of_a_quoted_secret() {
        for (text, masked) in [
            (
                r#"app --password "my secret phrase" --port 80"#,
                "app --password [redacted] --port 80",
            ),
            (
                r#"app --password="my secret phrase" -v"#,
                r#"app --password="[redacted]" -v"#,
            ),
            (
                r#"app "--password=my secret; phrase" -v"#,
                r#"app "--password=[redacted]" -v"#,
            ),
            (r#"app "/pwd=my secret" -v"#, r#"app "/pwd=[redacted]" -v"#),
            (
                r#"app "--password" "my secret" -v"#,
                r#"app "--password" [redacted] -v"#,
            ),
            (
                "app --password 'my secret' -v",
                "app --password [redacted] -v",
            ),
            (
                r#"app --password "a \"b\" c" -v"#,
                "app --password [redacted] -v",
            ),
            (
                r#"app --password "a""b c" -v"#,
                "app --password [redacted] -v",
            ),
            (
                r#"app --password my" secret "phrase -v"#,
                "app --password [redacted] -v",
            ),
            (r#"app /pwd:"my secret" -v"#, "app /pwd:[redacted] -v"),
            (
                r#"app "-Password:my secret" -v"#,
                r#"app "-Password:[redacted]" -v"#,
            ),
            // Inside another command.
            (
                r#"cmd /c "app --password "my secret"" -v"#,
                r#"cmd /c "app --password [redacted]" -v"#,
            ),
            (
                r#"cmd /c "app --password \"my secret\" -v" x"#,
                r#"cmd /c "app --password [redacted] -v" x"#,
            ),
            (
                r#"cmd /c "app --password=\"my secret\" -v" x"#,
                r#"cmd /c "app --password=\"[redacted]\" -v" x"#,
            ),
            (
                r#"cmd /c "app --password hunter2" "a b""#,
                r#"cmd /c "app --password [redacted]" "a b""#,
            ),
            // Fields of a connection string.
            (
                r#"db "Data Source=x;Password=my secret;Database=d e""#,
                r#"db "Data Source=x;Password=[redacted];Database=d e""#,
            ),
            // Never closed: nothing after it can be trusted, on this line.
            (
                "app --password \"my secret phrase\nuser: x",
                "app --password [redacted]\nuser: x",
            ),
        ] {
            assert_eq!(r(text), masked, "{text}");
        }
    }

    #[test]
    fn masks_a_whole_flag_value_with_separators() {
        assert_eq!(
            r("app --password=p;4s,s&x --port=80"),
            "app --password=[redacted] --port=80"
        );
    }

    #[test]
    fn masks_passwords_attached_to_a_short_flag() {
        for (text, masked) in [
            ("app -phunter2 -v", "app -p[redacted] -v"),
            ("app -ppassword1 hunter", "app -p[redacted] [redacted]"),
            (
                r#""C:\Program Files\MySQL\bin\mysql.exe" -uroot -phunter db"#,
                r#""C:\Program Files\MySQL\bin\mysql.exe" -uroot -p[redacted] db"#,
            ),
            (
                r#"mysqldump -p"my secret phrase" db"#,
                "mysqldump -p[redacted] db",
            ),
            (
                r#"mysqldump "-pmy secret phrase" db"#,
                r#"mysqldump "-p[redacted]" db"#,
            ),
            (
                r#"cmd /c "7z.exe x a.7z -phunter" "b c""#,
                r#"cmd /c "7z.exe x a.7z -p[redacted]" "b c""#,
            ),
            ("rar a -hphunter x.rar", "rar a -hp[redacted] x.rar"),
            (
                "sqlcmd -S db -U sa -Phunter",
                "sqlcmd -S db -U sa -P[redacted]",
            ),
            ("redis-cli -a hunter ping", "redis-cli -a [redacted] ping"),
            (
                "schtasks /create /RU bob /RP hunter",
                "schtasks /create /RU bob /RP [redacted]",
            ),
        ] {
            assert_eq!(r(text), masked, "{text}");
        }
    }

    #[test]
    fn masks_user_and_password_pairs() {
        for (text, masked) in [
            (
                "curl -u bob:hunter2 https://h.example/",
                "curl -u [redacted] https://h.example/",
            ),
            (
                r#"curl.exe -sSu "bob:my secret" -v"#,
                "curl.exe -sSu [redacted] -v",
            ),
            ("curl -ubob:hunter2 -v", "curl -u[redacted] -v"),
            ("curl --user bob:hunter2 -v", "curl --user [redacted] -v"),
            (
                "curl --proxy-user bob:hunter2 -v",
                "curl --proxy-user [redacted] -v",
            ),
            ("curl -u 1000:1234 -v", "curl -u [redacted] -v"),
            ("other -u bob:hunter2 -v", "other -u [redacted] -v"),
        ] {
            assert_eq!(r(text), masked, "{text}");
        }
    }

    #[test]
    fn keeps_ordinary_short_flags() {
        for text in [
            r"python -u C:\app\main.py",
            "docker run -u 1000:1000 -p8080:80 image",
            "psql -U postgres -d shop",
            "curl -o out.txt -L https://h.example/",
            "mysql -P3306 -uroot shop",
            "app -port8080 -pid1234 -profile2 -pix_fmt yuv420p",
            r"app -pC:\data1 -p:Version=1a",
            r#"firefox.exe -contentproc -parentBuildID 20261201 -prefsLen 1a "x y" tab"#,
        ] {
            assert_eq!(r(text), text);
        }
    }

    #[test]
    fn masks_url_credentials_and_query_secrets() {
        assert_eq!(
            r("git fetch https://bob:pa55@example.com/repo.git"),
            "git fetch https://[redacted]@example.com/repo.git"
        );
        assert_eq!(
            r("open https://h.example/cb?code=1&access_token=xyz&state=2"),
            "open https://h.example/cb?code=1&access_token=[redacted]&state=2"
        );
        assert_eq!(
            r("db Server=x;User Id=sa;Password=p4ss;Database=d"),
            "db Server=x;User Id=sa;Password=[redacted];Database=d"
        );
    }

    #[test]
    fn masks_well_known_tokens_and_long_blobs() {
        let key = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz";
        assert_eq!(r(&format!("run {key}")), "run [redacted]");
        assert_eq!(r("AKIAIOSFODNN7EXAMPLE"), "[redacted]");
        assert_eq!(r("ghp_abcdefghijklmnopqrstuvwxyz0123456789"), "[redacted]");
        let blob = "Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MGFiY2RlZmdoaWprbG1ub3A=";
        assert_eq!(r(&format!("x {blob}")), "x [redacted]");
        // GUIDs, paths and ordinary flags stay readable.
        let guid = "{8A7B1C2D-1111-2222-3333-444455556666}";
        assert_eq!(r(guid), guid);
        let chrome = r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --type=renderer --field-trial-handle=1234,i,5678"#;
        assert_eq!(r(chrome), chrome);
        assert_eq!(
            r("svchost.exe -k netsvcs -p -s Schedule"),
            "svchost.exe -k netsvcs -p -s Schedule"
        );
    }

    #[test]
    fn hides_the_account_name() {
        assert_eq!(
            r(r"C:\Users\Ersin\AppData\Local\app.exe"),
            r"C:\Users\<user>\AppData\Local\app.exe"
        );
        assert_eq!(
            r(r"C:\Users\someone\x.exe and C:\Users\Public\y.exe"),
            r"C:\Users\<user>\x.exe and C:\Users\Public\y.exe"
        );
        assert_eq!(r(r"user: DESKTOP\ERSIN"), r"user: DESKTOP\<user>");
        // Short names are not replaced everywhere (too many false hits).
        let short = Redactor {
            user_name: Some("al".into()),
        };
        assert_eq!(short.redact("alpha"), "alpha");
    }

    #[test]
    fn keeps_whitespace_and_lines() {
        let text = "line one\n  indented --secret=x\n\nend";
        assert_eq!(r(text), "line one\n  indented --secret=[redacted]\n\nend");
    }

    #[test]
    fn hides_the_account_name_when_unicode_changes_byte_length() {
        assert_eq!(
            r(r"user: DESKTOP\ERSIN running İstanbul"),
            r"user: DESKTOP\<user> running İstanbul"
        );
        assert_eq!(r("K ERSIN ẞ ersin"), "K <user> ẞ <user>");
    }
}
