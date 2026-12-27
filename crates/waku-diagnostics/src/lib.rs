/// Mask common credentials and the home directory before displaying or logging daemon errors.
pub fn redact_daemon_diagnostic(input: &str) -> String {
    const SECRET_KEYS: [&str; 19] = [
        "refresh-token",
        "refresh_token",
        "access-token",
        "access_token",
        "client-secret",
        "client_secret",
        "private-key",
        "private_key",
        "api_key",
        "api-key",
        "apikey",
        "authorization",
        "password",
        "passwd",
        "secret",
        "api key",
        "cookie",
        "credential",
        "token",
    ];

    let input = redact_url_userinfo(input);
    let lowercase = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;
    while cursor < input.len() {
        if let Some((value_start, value_end)) = bearer_value_range(bytes, &lowercase, cursor) {
            output.push_str(&input[cursor..value_start]);
            output.push_str("[REDACTED]");
            cursor = value_end;
            continue;
        }
        if let Some((value_start, value_end)) =
            secret_value_range(bytes, &lowercase, cursor, &SECRET_KEYS)
        {
            output.push_str(&input[cursor..value_start]);
            output.push_str("[REDACTED]");
            cursor = value_end;
            continue;
        }
        let character = input[cursor..]
            .chars()
            .next()
            .expect("cursor is before the end of the string");
        output.push(character);
        cursor += character.len_utf8();
    }

    if let Some(home) = dirs::home_dir().and_then(|path| path.into_os_string().into_string().ok())
        && !home.is_empty()
    {
        output = output.replace(&home, "~");
    }
    output
}

fn bearer_value_range(bytes: &[u8], lowercase: &str, start: usize) -> Option<(usize, usize)> {
    if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
        return None;
    }
    if !lowercase.get(start..)?.starts_with("bearer") {
        return None;
    }
    let mut value_start = start + "bearer".len();
    if !bytes.get(value_start).is_some_and(u8::is_ascii_whitespace) {
        return None;
    }
    while bytes.get(value_start).is_some_and(u8::is_ascii_whitespace) {
        value_start += 1;
    }
    let mut value_end = value_start;
    while let Some(byte) = bytes.get(value_end) {
        if byte.is_ascii_whitespace() || matches!(*byte, b'"' | b'\'' | b',' | b';') {
            break;
        }
        value_end += 1;
    }
    (value_end > value_start).then_some((value_start, value_end))
}

fn secret_value_range(
    bytes: &[u8],
    lowercase: &str,
    start: usize,
    keys: &[&str],
) -> Option<(usize, usize)> {
    if start > 0 && bytes[start - 1].is_ascii_alphanumeric() {
        let camel_case_boundary = bytes[start - 1].is_ascii_lowercase()
            && bytes.get(start).is_some_and(u8::is_ascii_uppercase);
        if !camel_case_boundary {
            return None;
        }
    }
    let key = keys.iter().find(|key| {
        lowercase
            .get(start..)
            .is_some_and(|tail| tail.starts_with(**key))
    })?;
    let key_end = start + key.len();
    if bytes
        .get(key_end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'-'))
    {
        return None;
    }

    let mut separator = key_end;
    if bytes
        .get(separator)
        .is_some_and(|byte| matches!(*byte, b'"' | b'\'') && start > 0 && bytes[start - 1] == *byte)
    {
        separator += 1;
    }
    let mut value_start = separator;
    let mut had_space = false;
    while bytes.get(value_start).is_some_and(u8::is_ascii_whitespace) {
        had_space = true;
        value_start += 1;
    }
    if bytes
        .get(value_start)
        .is_some_and(|byte| matches!(*byte, b':' | b'='))
    {
        value_start += 1;
        while bytes.get(value_start).is_some_and(u8::is_ascii_whitespace) {
            value_start += 1;
        }
    } else if had_space && start >= 2 && &bytes[start - 2..start] == b"--" {
        // `--token value` and similar CLI options.
    } else {
        return None;
    }

    let Some(first) = bytes.get(value_start).copied() else {
        return None;
    };
    if matches!(first, b'"' | b'\'') {
        let quote = first;
        let content_start = value_start + 1;
        let mut end = content_start;
        while end < bytes.len() {
            if bytes[end] == quote && (end == content_start || bytes[end - 1] != b'\\') {
                return (end > content_start).then_some((content_start, end));
            }
            end += 1;
        }
        return (content_start < bytes.len()).then_some((content_start, bytes.len()));
    }

    let whole_field = *key == "authorization" || *key == "cookie";
    let mut value_end = value_start;
    while let Some(byte) = bytes.get(value_end) {
        let delimiter = if whole_field {
            matches!(*byte, b',' | b';' | b'}' | b']' | b'"' | b'\'')
        } else {
            byte.is_ascii_whitespace() || matches!(*byte, b',' | b';' | b'}' | b']' | b'"' | b'\'')
        };
        if delimiter {
            break;
        }
        value_end += 1;
    }
    (value_end > value_start).then_some((value_start, value_end))
}

fn redact_url_userinfo(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(scheme) = input.get(cursor..).and_then(|tail| tail.find("://")) {
        let authority_start = cursor + scheme + 3;
        let authority_end = input[authority_start..]
            .find(|character: char| matches!(character, '/' | '?' | '#' | ' ' | '\t' | '\r' | '\n'))
            .map_or(input.len(), |offset| authority_start + offset);
        let authority = &input[authority_start..authority_end];
        if let Some(user_info_end) = authority.rfind('@') {
            output.push_str(&input[cursor..authority_start]);
            output.push_str("[REDACTED]@");
            cursor = authority_start + user_info_end + 1;
        } else {
            output.push_str(&input[cursor..authority_end]);
            cursor = authority_end;
        }
    }
    output.push_str(&input[cursor..]);
    output
}

#[test]
fn masks_credentials_while_preserving_failure_context() {
    let message = "403 https://user:pass@example.test/run?token=abc Authorization: Bearer xyz";
    assert_eq!(
        redact_daemon_diagnostic(message),
        "403 https://[REDACTED]@example.test/run?token=[REDACTED] Authorization: [REDACTED]"
    );
}
