//! Bounded native-directory import. No project script or user JavaScript runs.
//! A prepared import owns frozen bytes; committing it never reopens the source.

use super::manifest::{compute_tree_hash, mime_for_path, validate_manifest, validate_path};
use super::store::{read_bounded, same_state, SafeDir};
use super::{WebAppFile, WebAppManifest, MAX_FILES, MAX_FILE_BYTES, MAX_TOTAL_BYTES};
use crate::backup::manifest::sha256_bytes;
use crate::contract::{AppError, AppResult};
use std::collections::BTreeMap;
use std::fs::Metadata;
use std::path::Path;

const MAX_VISITED_ENTRIES: usize = 10_000;
const MAX_DEPTH: usize = 64;

fn check_cancelled(cancelled: &dyn Fn() -> bool) -> AppResult<()> {
    if cancelled() {
        return Err(AppError::invalid(
            "webapp import cancelled because its native window closed",
        ));
    }
    Ok(())
}

#[derive(Debug)]
pub struct PreparedImport {
    pub manifest: WebAppManifest,
    pub files: BTreeMap<String, Vec<u8>>,
    pub warnings: Vec<String>,
}

impl PreparedImport {
    pub fn manifest(&self) -> &WebAppManifest {
        &self.manifest
    }
    pub fn files(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.files
    }
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    pub fn total_bytes(&self) -> u64 {
        self.manifest.total_bytes()
    }
    pub fn into_parts(self) -> (WebAppManifest, BTreeMap<String, Vec<u8>>, Vec<String>) {
        (self.manifest, self.files, self.warnings)
    }
}

/// Known credentials, authentication configuration, dependencies, VCS metadata,
/// and source maps never enter an M1 imported-dist artifact. No opt-out exists.
pub fn is_excluded_path(path: &str) -> bool {
    path.split('/').any(|component| {
        let name = component.to_ascii_lowercase();
        matches!(
            name.as_str(),
            ".git"
                | "node_modules"
                | ".ssh"
                | ".aws"
                | ".azure"
                | ".kube"
                | ".npmrc"
                | ".yarnrc"
                | ".yarnrc.yml"
                | ".pnpmrc"
                | ".netrc"
                | "_netrc"
                | ".git-credentials"
                | ".pypirc"
                | "credentials"
                | "credentials.json"
                | "credentials.yml"
                | "credentials.yaml"
                | "auth.json"
                | "auth.yaml"
                | "token.json"
                | "tokens.json"
                | "secrets.json"
                | "secrets.yaml"
                | "secrets.yml"
                | "id_rsa"
                | "id_ed25519"
                | "id_ecdsa"
                | "id_dsa"
        ) || name.starts_with(".env")
            || name.starts_with("service-account")
            || name.starts_with("service_account")
            || name.ends_with(".map")
            || [".pem", ".key", ".p12", ".pfx", ".keystore", ".jks"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
    })
}

struct Scan {
    states: BTreeMap<String, Metadata>,
    files: BTreeMap<String, Vec<u8>>,
    warnings: Vec<String>,
    visited: usize,
    file_count: usize,
    total_bytes: u64,
    freeze: bool,
}

impl Scan {
    fn new(freeze: bool) -> Self {
        Self {
            states: BTreeMap::new(),
            files: BTreeMap::new(),
            warnings: Vec::new(),
            visited: 0,
            file_count: 0,
            total_bytes: 0,
            freeze,
        }
    }

    fn walk(
        &mut self,
        directory: &SafeDir,
        prefix: &str,
        depth: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> AppResult<()> {
        check_cancelled(cancelled)?;
        if depth > MAX_DEPTH {
            return Err(AppError::invalid("webapp directory exceeds depth 64"));
        }
        let before = directory.metadata()?;
        let names = directory.names(MAX_VISITED_ENTRIES.saturating_sub(self.visited))?;
        self.visited += names.len();
        for name in names {
            check_cancelled(cancelled)?;
            let path = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let excluded = is_excluded_path(&path);
            if !excluded {
                validate_path(&path)?;
            }
            // Open the entry itself without following links. NONBLOCK on Unix
            // prevents malicious FIFO/device entries hanging a preview scan.
            let opened = directory.open_child(&name)?;
            let metadata = opened
                .metadata()
                .map_err(|e| AppError::invalid(format!("cannot inspect webapp entry: {e}")))?;
            if !metadata.is_file() && !metadata.is_dir() {
                return Err(AppError::invalid(
                    "webapp import rejects links, sockets and device files",
                ));
            }
            if excluded {
                if self.freeze {
                    self.warnings
                        .push(format!("已排除敏感文件、依赖或 source map：{path}"));
                }
                continue;
            }
            if metadata.is_dir() {
                let child = directory.child_dir(&name)?;
                if !same_state(&metadata, &child.metadata()?) {
                    return Err(AppError::invalid(
                        "webapp directory changed during import; inspect again",
                    ));
                }
                self.walk(&child, &path, depth + 1, cancelled)?;
            } else {
                self.file_count += 1;
                if self.file_count > MAX_FILES {
                    return Err(AppError::invalid("webapp exceeds 2000 file limit"));
                }
                if metadata.len() > MAX_FILE_BYTES {
                    return Err(AppError::invalid("webapp file exceeds 20 MiB limit"));
                }
                self.total_bytes = self
                    .total_bytes
                    .checked_add(metadata.len())
                    .filter(|total| *total <= MAX_TOTAL_BYTES)
                    .ok_or_else(|| AppError::invalid("webapp exceeds 100 MiB total limit"))?;
                if self.freeze {
                    let (bytes, after) = read_bounded(opened, MAX_FILE_BYTES)?;
                    if !same_state(&metadata, &after) {
                        return Err(AppError::invalid(
                            "webapp source changed during import; inspect again",
                        ));
                    }
                    check_cancelled(cancelled)?;
                    self.files.insert(path.clone(), bytes);
                }
                self.states.insert(path, metadata);
            }
        }
        check_cancelled(cancelled)?;
        let after = directory.metadata()?;
        if !same_state(&before, &after) {
            return Err(AppError::invalid(
                "webapp directory changed during import; inspect again",
            ));
        }
        self.states.insert(prefix.to_owned(), after);
        Ok(())
    }
}

/// This intentionally conservative check is an M1 compatibility gate, not a JS
/// parser or proof of no network access. Native preview policy must enforce the
/// actual network/navigation boundary, including dynamically constructed URLs.
pub fn compatibility_warnings(files: &BTreeMap<String, Vec<u8>>) -> AppResult<Vec<String>> {
    let mut warnings = Vec::new();
    for (path, bytes) in files {
        if !mime_for_path(path).1 {
            continue;
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| AppError::invalid(format!("webapp text file must be UTF-8: {path}")))?;
        validate_compatibility(path, mime_for_path(path).0, text)?;
        let lower = text.to_ascii_lowercase();
        if ["https:", "http:", "wss:", "ws:"]
            .iter()
            .any(|needle| lower.contains(needle))
        {
            warnings.push(format!("{path} 包含外部 URL；默认离线，不保证该依赖可用"));
        }
        if [
            "serviceworker",
            "new worker",
            "sharedworker",
            "history.pushstate",
            "history.replacestate",
            "websocket",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
        {
            warnings.push(format!(
                "{path} 可能使用 M1 不支持的 worker、持久化或 history 路由能力"
            ));
        }
    }
    Ok(warnings)
}

/// Shared by directory preflight and preview registration. This is a bounded,
/// conservative compatibility check, not a parser, network filter or rewriter.
/// In particular a hash-router's ordinary `/route` strings are not asset URLs.
pub(super) fn validate_compatibility(path: &str, mime: &str, text: &str) -> AppResult<()> {
    if !(mime.starts_with("text/html")
        || mime.starts_with("text/css")
        || mime.starts_with("text/javascript"))
    {
        return Ok(());
    }
    let decoded = decode_source_escapes(text);
    let lower = decoded.to_ascii_lowercase();
    let incompatible = || {
        AppError::invalid(format!("网页预览暂不支持根相对资源路径：{path}。请在外部以相对 base（例如 ./）与 hash 路由重新构建；不会静默改写 JS，也不提供 history 回退。"))
    };
    if mime.starts_with("text/html") {
        for tag in html_tags(text) {
            let name = tag
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if name.eq_ignore_ascii_case("base") {
                return Err(AppError::invalid("网页预览不支持 HTML base 标签；请在外部构建时设置相对 base，而非修改页面 URL 解析。"));
            }
            for (name, value) in html_attributes(tag) {
                if [
                    "src",
                    "href",
                    "srcset",
                    "poster",
                    "action",
                    "formaction",
                    "data",
                ]
                .iter()
                .any(|candidate| name.eq_ignore_ascii_case(candidate))
                {
                    let value = decode_html_url(value);
                    if value
                        .split(',')
                        .any(|url| url.trim_start().starts_with(['/', '\\']))
                    {
                        return Err(incompatible());
                    }
                }
            }
        }
    }
    // Common externally built root-assets literals, including JS/CSS escapes.
    // Ordinary '/route' strings used by hash-router definitions remain data.
    if ["\"/assets", "'/assets", "`/assets"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        return Err(incompatible());
    }
    for marker in [
        "url(", "@import", "import(", "import (", "import ", "from ", "new url(",
    ] {
        for (index, _) in lower.match_indices(marker) {
            let tail = lower[index + marker.len()..].trim_start();
            let value = tail
                .strip_prefix(['\'', '"', '`'])
                .unwrap_or(tail)
                .trim_start();
            if value.starts_with('/') {
                return Err(incompatible());
            }
        }
    }
    Ok(())
}

fn html_tags(mut remaining: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        let start = remaining.find('<')? + 1;
        let mut quote = None;
        let mut end = None;
        for (index, byte) in remaining.as_bytes()[start..].iter().copied().enumerate() {
            if quote == Some(byte) {
                quote = None;
            } else if quote.is_none() && matches!(byte, b'\'' | b'"') {
                quote = Some(byte);
            } else if quote.is_none() && byte == b'>' {
                end = Some(start + index);
                break;
            }
        }
        let end = end?;
        let tag = &remaining[start..end];
        remaining = &remaining[end + 1..];
        Some(tag)
    })
}

fn html_attributes(tag: &str) -> impl Iterator<Item = (&str, &str)> {
    let bytes = tag.as_bytes();
    let mut position = tag
        .find(|c: char| c.is_ascii_whitespace() || c == '/')
        .unwrap_or(tag.len());
    std::iter::from_fn(move || loop {
        if position == bytes.len() {
            return None;
        }
        while position < bytes.len()
            && (bytes[position].is_ascii_whitespace() || bytes[position] == b'/')
        {
            position += 1;
        }
        let start = position;
        while position < bytes.len()
            && !bytes[position].is_ascii_whitespace()
            && !matches!(bytes[position], b'=' | b'/')
        {
            position += 1;
        }
        let name = &tag[start..position];
        while position < bytes.len() && bytes[position].is_ascii_whitespace() {
            position += 1;
        }
        if position == bytes.len() || bytes[position] != b'=' {
            continue;
        }
        position += 1;
        while position < bytes.len() && bytes[position].is_ascii_whitespace() {
            position += 1;
        }
        if position == bytes.len() {
            return None;
        }
        let quote = matches!(bytes[position], b'\'' | b'"').then_some(bytes[position]);
        if quote.is_some() {
            position += 1;
        }
        let start = position;
        while position < bytes.len()
            && match quote {
                Some(quote) => bytes[position] != quote,
                None => !bytes[position].is_ascii_whitespace(),
            }
        {
            position += 1;
        }
        let value = &tag[start..position];
        if quote.is_some() && position < bytes.len() {
            position += 1;
        }
        return Some((name, value));
    })
}

fn decode_html_url(value: &str) -> String {
    let mut decoded = String::new();
    let mut remaining = value;
    while let Some(index) = remaining.find('&') {
        decoded.push_str(&remaining[..index]);
        let entity = &remaining[index + 1..];
        let numeric = entity.strip_prefix('#').and_then(|digits| {
            let (digits, radix, prefix) = if digits.starts_with(['x', 'X']) {
                (&digits[1..], 16, 2)
            } else {
                (digits, 10, 1)
            };
            let count = digits.chars().take_while(|c| c.is_digit(radix)).count();
            if count == 0 || count > 8 {
                return None;
            }
            let character = char::from_u32(u32::from_str_radix(&digits[..count], radix).ok()?)?;
            Some((character, prefix + count))
        });
        let named = [
            ("sol;", '/'),
            ("bsol;", '\\'),
            ("Tab;", '\t'),
            ("NewLine;", '\n'),
        ]
        .into_iter()
        .find(|(name, _)| entity.starts_with(name))
        .map(|(name, c)| (c, name.len()));
        if let Some((character, mut count)) = numeric.or(named) {
            if entity.as_bytes().get(count) == Some(&b';') {
                count += 1;
            }
            decoded.push(character);
            remaining = &entity[count..];
        } else {
            decoded.push('&');
            remaining = entity;
        }
    }
    decoded.push_str(remaining);
    decoded
}

fn decode_source_escapes(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        let Some(next) = chars.next() else {
            output.push('\\');
            break;
        };
        let max_hex = match next {
            'x' => 2,
            'u' => 4,
            _ if next.is_ascii_hexdigit() => 6,
            _ => 0,
        };
        if max_hex == 0 {
            output.push(next);
            continue;
        }
        let mut hex = String::new();
        if next.is_ascii_hexdigit() {
            hex.push(next);
        }
        while hex.len() < max_hex && chars.peek().is_some_and(char::is_ascii_hexdigit) {
            hex.push(chars.next().expect("peeked character"));
        }
        if let Some(decoded) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
            output.push(decoded);
            if next.is_ascii_hexdigit() && chars.peek().is_some_and(char::is_ascii_whitespace) {
                chars.next();
            }
        } else {
            output.push(next);
            output.push_str(&hex);
        }
    }
    output
}

pub fn scan_directory(root: &Path) -> AppResult<PreparedImport> {
    scan_directory_cancellable(root, || false)
}

pub(crate) fn scan_directory_cancellable(
    root: &Path,
    cancelled: impl Fn() -> bool,
) -> AppResult<PreparedImport> {
    scan_directory_checked(root, || {}, &cancelled)
}

#[cfg(test)]
fn scan_directory_inner(root: &Path, after_freeze: impl FnOnce()) -> AppResult<PreparedImport> {
    scan_directory_checked(root, after_freeze, &|| false)
}

fn scan_directory_checked(
    root: &Path,
    after_freeze: impl FnOnce(),
    cancelled: &dyn Fn() -> bool,
) -> AppResult<PreparedImport> {
    check_cancelled(cancelled)?;
    let directory = SafeDir::open(root, false)?;
    let mut frozen = Scan::new(true);
    frozen.walk(&directory, "", 0, cancelled)?;
    after_freeze();
    // Re-enumerate through the same anchored root, with the same bounds. This
    // detects observed additions/removals/replacements and changed metadata,
    // but does not pretend the host filesystem provides a transactional snapshot.
    let mut final_state = Scan::new(false);
    final_state.walk(&directory, "", 0, cancelled)?;
    if frozen.states.len() != final_state.states.len()
        || frozen.states.iter().any(|(path, state)| {
            final_state
                .states
                .get(path)
                .is_none_or(|after| !same_state(state, after))
        })
    {
        return Err(AppError::invalid(
            "webapp source changed during import; inspect again",
        ));
    }
    let html = frozen
        .files
        .get("index.html")
        .ok_or_else(|| AppError::invalid("webapp is missing index.html"))?;
    if std::str::from_utf8(html).map_or(true, |text| text.trim().is_empty()) {
        return Err(AppError::invalid(
            "webapp index.html must be nonempty UTF-8 HTML",
        ));
    }
    let files: Vec<WebAppFile> = frozen
        .files
        .iter()
        .map(|(path, bytes)| {
            check_cancelled(cancelled)?;
            let (mime_type, text) = mime_for_path(path);
            Ok(WebAppFile {
                path: path.clone(),
                sha256: sha256_bytes(bytes),
                size_bytes: bytes.len() as u64,
                mime_type: mime_type.to_owned(),
                text,
            })
        })
        .collect::<AppResult<_>>()?;
    let manifest = WebAppManifest {
        format_version: 1,
        payload_kind: "importedDist".to_owned(),
        entry_point: "index.html".to_owned(),
        tree_hash: compute_tree_hash("index.html", &files)?,
        files,
    };
    validate_manifest(&manifest)?;
    frozen
        .warnings
        .extend(compatibility_warnings(&frozen.files)?);
    check_cancelled(cancelled)?;
    Ok(PreparedImport {
        manifest,
        files: frozen.files,
        warnings: frozen.warnings,
    })
}

#[cfg(test)]
mod source_change_tests {
    use super::*;
    use std::fs;

    #[test]
    fn webapp_observed_source_change_between_copy_and_final_scan_is_rejected() {
        let parent = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = parent.join(format!("mc-webapp-change-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("index.html"), "<h1>original</h1>").unwrap();
        let error = scan_directory_inner(&root, || {
            fs::write(
                root.join("index.html"),
                "<h1>changed source with a different length</h1>",
            )
            .unwrap();
        })
        .unwrap_err();
        assert!(error.message.contains("changed"));
        let error = scan_directory_inner(&root, || {
            fs::write(root.join("new-file.bin"), [0, 255]).unwrap();
        })
        .unwrap_err();
        assert!(error.message.contains("changed"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn webapp_cancelled_native_scan_never_returns_a_prepared_snapshot() {
        let parent = fs::canonicalize(std::env::temp_dir()).unwrap();
        let root = parent.join(format!("mc-webapp-cancel-{}", uuid::Uuid::now_v7()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("index.html"), "<h1>cancelled</h1>").unwrap();
        let error = scan_directory_cancellable(&root, || true).unwrap_err();
        assert!(error.message.contains("cancelled"));
        let checks = std::cell::Cell::new(0);
        let error = scan_directory_cancellable(&root, || {
            checks.set(checks.get() + 1);
            checks.get() >= 4
        })
        .unwrap_err();
        assert!(error.message.contains("cancelled"));
        assert!(checks.get() >= 4, "cancellation is rechecked during a scan");
        fs::remove_dir_all(root).unwrap();
    }
}
