use anyhow::{anyhow, Context, Result};
use baton_schema::{ExportSanitizationReport, ProviderConfig, WorkflowGraph};
use regex::{Captures, Regex};
use std::collections::HashSet;
use std::io::Write;
use std::process::{Command, Stdio};

pub const KEYCHAIN_PREFIX: &str = "keychain://baton/";
const KEYCHAIN_SERVICE: &str = "baton";

/// True when the stored secret is an OS keychain reference (`keychain://baton/<id>`).
pub fn is_keychain_ref(raw: &str) -> bool {
    raw.trim().starts_with(KEYCHAIN_PREFIX)
}

/// Extract the keychain account identifier from a `keychain://baton/<account>` reference.
pub fn keychain_account(raw: &str) -> Option<&str> {
    raw.trim()
        .strip_prefix(KEYCHAIN_PREFIX)
        .filter(|s| !s.is_empty() && is_safe_account_id(s))
}

/// True when the string contains at least one `${ENV_VAR}` placeholder.
pub fn contains_env_placeholder(raw: &str) -> bool {
    env_placeholder_regex().is_match(raw)
}

/// True when the entire trimmed string is a single `${ENV_VAR}` placeholder.
pub fn is_pure_env_placeholder(raw: &str) -> bool {
    let trimmed = raw.trim();
    if let Some(m) = env_placeholder_regex().find(trimmed) {
        m.start() == 0 && m.end() == trimmed.len()
    } else {
        false
    }
}

fn env_placeholder_regex() -> Regex {
    Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)\}").expect("valid env placeholder regex")
}

fn is_safe_account_id(account: &str) -> bool {
    !account.is_empty()
        && account.len() <= 128
        && account
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn keychain_disabled() -> bool {
    std::env::var("BATON_DISABLE_KEYCHAIN")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes"))
        .unwrap_or(false)
}

/// Resolve `${ENV_VAR}` placeholders in any configuration string.
/// `${WORKSPACE}` falls back to `BATON_WORKSPACE` or the current working directory.
/// Unset variables remain intact in non-secret strings unless `strip_missing` is true.
pub fn resolve_env_placeholders(input: &str) -> String {
    resolve_env_inner(input, false).0
}

fn resolve_env_inner(input: &str, strip_missing: bool) -> (String, Vec<String>) {
    let re = env_placeholder_regex();
    let mut missing = Vec::new();
    let replaced = re.replace_all(input, |caps: &Captures| {
        let name = &caps[1];
        if let Ok(val) = std::env::var(name) {
            return val;
        }
        if name == "WORKSPACE" {
            if let Ok(ws) = std::env::var("BATON_WORKSPACE") {
                if !ws.trim().is_empty() {
                    return ws;
                }
            }
            if let Ok(cwd) = std::env::current_dir() {
                return cwd.to_string_lossy().to_string();
            }
        }
        missing.push(name.to_string());
        if strip_missing {
            String::new()
        } else {
            caps[0].to_string()
        }
    });
    (replaced.into_owned(), missing)
}

/// Resolve a secret string from OS Keychain (`keychain://baton/<id>`), `${ENV_VAR}`, or raw text.
pub fn resolve_secret_value(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if let Some(account) = keychain_account(trimmed) {
        return keychain_get(account).with_context(|| {
            format!(
                "无法从系统钥匙串读取凭据 `{account}`，请在接入源设置重新保存或改用 ${{ENV_VAR}} 环境变量。"
            )
        });
    }
    if contains_env_placeholder(trimmed) {
        let (resolved, missing) = resolve_env_inner(trimmed, true);
        if !missing.is_empty() {
            return Err(anyhow!(
                "环境变量 {} 未设置，无法解析 API 密钥占位符。",
                missing.join(", ")
            ));
        }
        return Ok(resolved);
    }
    Ok(raw.to_string())
}

/// Return a runtime-resolved copy of `ProviderConfig` without mutating or persisting secrets.
pub fn resolve_provider_runtime(provider: &ProviderConfig) -> Result<ProviderConfig> {
    let mut resolved = provider.clone();
    if !provider.api_key.trim().is_empty() {
        resolved.api_key = resolve_secret_value(&provider.api_key)?;
    }
    resolved.base_url = resolve_env_placeholders(&provider.base_url);
    for value in resolved.extra_headers.values_mut() {
        if contains_env_placeholder(value) || is_keychain_ref(value) {
            *value = resolve_secret_value(value)?;
        }
    }
    Ok(resolved)
}

/// Persist a provider's API key into the host OS keychain when available.
/// Returns `(stored_value_for_sqlite, stored_in_keychain)`.
/// Leaves empty strings, `${ENV_VAR}` placeholders, and existing `keychain://` references untouched.
pub fn store_provider_secret(provider_id: &str, raw_key: &str) -> (String, bool) {
    let trimmed = raw_key.trim();
    if trimmed.is_empty() || is_keychain_ref(trimmed) || is_pure_env_placeholder(trimmed) {
        return (trimmed.to_string(), false);
    }
    if !is_safe_account_id(provider_id) {
        return (raw_key.to_string(), false);
    }
    match keychain_set(provider_id, trimmed) {
        Ok(()) => (format!("{KEYCHAIN_PREFIX}{provider_id}"), true),
        Err(err) => {
            tracing::warn!(
                provider_id,
                error = %err,
                "系统钥匙串不可用，API Key 暂回退保存到本地数据库（无头环境建议改用 ${{ENV_VAR}} 占位符）"
            );
            (raw_key.to_string(), false)
        }
    }
}

/// Best-effort deletion of a provider's credential from the OS keychain.
pub fn delete_provider_secret(provider_id: &str) {
    if is_safe_account_id(provider_id) && !keychain_disabled() {
        let _ = keychain_delete(provider_id);
    }
}

/// Store a secret in the host OS credential store without exposing the secret in process argv where supported.
pub fn keychain_set(account: &str, secret: &str) -> Result<()> {
    if keychain_disabled() {
        return Err(anyhow!("keychain disabled via BATON_DISABLE_KEYCHAIN"));
    }
    if !is_safe_account_id(account) {
        return Err(anyhow!("invalid keychain account identifier: {account}"));
    }
    if secret.contains('\n') || secret.contains('\r') || secret.contains('\0') {
        return Err(anyhow!("secret contains unsupported control characters"));
    }

    #[cfg(target_os = "macos")]
    {
        // Feed command via `security -i` stdin so the secret never appears in `ps` argv.
        let escaped = secret.replace('\\', "\\\\").replace('"', "\\\"");
        let cmd_line = format!(
            "add-generic-password -U -s \"{KEYCHAIN_SERVICE}\" -a \"{account}\" -w \"{escaped}\"\n"
        );
        let mut child = Command::new("security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to invoke macOS security tool")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(cmd_line.as_bytes())?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(anyhow!(
                "macOS Keychain write failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        let label = format!("Baton API Key ({account})");
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                "--label",
                &label,
                "service",
                KEYCHAIN_SERVICE,
                "account",
                account,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to invoke Linux secret-tool (libsecret)")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(secret.as_bytes())?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(anyhow!(
                "Linux Secret Service write failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let target = format!("{KEYCHAIN_SERVICE}:{account}");
        let script = r#"
$ErrorActionPreference = 'Stop'
$Target = $env:BATON_CRED_TARGET
$User = $env:BATON_CRED_ACCOUNT
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
$Secret = [Console]::In.ReadToEnd()
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class BatonCred {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct CREDENTIAL {
        public uint Flags;
        public uint Type;
        public string TargetName;
        public string Comment;
        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
        public uint CredentialBlobSize;
        public IntPtr CredentialBlob;
        public uint Persist;
        public uint AttributeCount;
        public IntPtr Attributes;
        public string TargetAlias;
        public string UserName;
    }
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool CredWriteW(ref CREDENTIAL userCredential, uint flags);
    public static bool Write(string target, string user, string secret) {
        byte[] bytes = Encoding.UTF8.GetBytes(secret);
        IntPtr ptr = Marshal.AllocCoTaskMem(bytes.Length);
        try {
            Marshal.Copy(bytes, 0, ptr, bytes.Length);
            var cred = new CREDENTIAL {
                Type = 1,
                TargetName = target,
                UserName = user,
                CredentialBlobSize = (uint)bytes.Length,
                CredentialBlob = ptr,
                Persist = 2
            };
            return CredWriteW(ref cred, 0);
        } finally {
            Marshal.FreeCoTaskMem(ptr);
        }
    }
}
"@
if (-not [BatonCred]::Write($Target, $User, $Secret)) { exit 1 }
"#;
        let mut child = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script,
            ])
            .env("BATON_CRED_TARGET", &target)
            .env("BATON_CRED_ACCOUNT", account)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to invoke Windows Credential Manager")?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(secret.as_bytes())?;
        }
        let output = child.wait_with_output()?;
        if !output.status.success() {
            return Err(anyhow!(
                "Windows Credential Manager write failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = secret;
        Err(anyhow!("OS keychain is not supported on this platform"))
    }
}

/// Read a secret from the host OS credential store.
pub fn keychain_get(account: &str) -> Result<String> {
    if keychain_disabled() {
        return Err(anyhow!("keychain disabled via BATON_DISABLE_KEYCHAIN"));
    }
    if !is_safe_account_id(account) {
        return Err(anyhow!("invalid keychain account identifier: {account}"));
    }

    #[cfg(target_os = "macos")]
    {
        let output = Command::new("security")
            .args([
                "find-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                account,
                "-w",
            ])
            .stdin(Stdio::null())
            .output()
            .context("failed to invoke macOS security tool")?;
        if !output.status.success() {
            return Err(anyhow!(
                "macOS Keychain lookup failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(&['\r', '\n'][..])
            .to_string())
    }

    #[cfg(target_os = "linux")]
    {
        let output = Command::new("secret-tool")
            .args(["lookup", "service", KEYCHAIN_SERVICE, "account", account])
            .stdin(Stdio::null())
            .output()
            .context("failed to invoke Linux secret-tool")?;
        if !output.status.success() {
            return Err(anyhow!(
                "Linux Secret Service lookup failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end_matches(&['\r', '\n'][..])
            .to_string())
    }

    #[cfg(target_os = "windows")]
    {
        let target = format!("{KEYCHAIN_SERVICE}:{account}");
        let script = r#"
$ErrorActionPreference = 'Stop'
$Target = $env:BATON_CRED_TARGET
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
using System.Text;
public static class BatonCredRead {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct CREDENTIAL {
        public uint Flags;
        public uint Type;
        public string TargetName;
        public string Comment;
        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
        public uint CredentialBlobSize;
        public IntPtr CredentialBlob;
        public uint Persist;
        public uint AttributeCount;
        public IntPtr Attributes;
        public string TargetAlias;
        public string UserName;
    }
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool CredReadW(string target, uint type, uint flags, out IntPtr credPtr);
    [DllImport("advapi32.dll", SetLastError = true)]
    public static extern void CredFree(IntPtr credPtr);
    public static string Read(string target) {
        IntPtr ptr;
        if (!CredReadW(target, 1, 0, out ptr)) return null;
        try {
            var cred = Marshal.PtrToStructure<CREDENTIAL>(ptr);
            byte[] bytes = new byte[cred.CredentialBlobSize];
            if (cred.CredentialBlobSize > 0) Marshal.Copy(cred.CredentialBlob, bytes, 0, bytes.Length);
            return Encoding.UTF8.GetString(bytes);
        } finally {
            CredFree(ptr);
        }
    }
}
"@
$val = [BatonCredRead]::Read($Target)
if ($null -eq $val) { exit 1 }
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::Out.Write($val)
"#;
        let output = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script,
            ])
            .env("BATON_CRED_TARGET", &target)
            .stdin(Stdio::null())
            .output()
            .context("failed to invoke Windows Credential Manager")?;
        if !output.status.success() {
            return Err(anyhow!("Windows Credential Manager lookup failed"));
        }
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Err(anyhow!("OS keychain is not supported on this platform"))
    }
}

/// Remove a secret from the host OS credential store.
pub fn keychain_delete(account: &str) -> Result<()> {
    if keychain_disabled() || !is_safe_account_id(account) {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("security")
            .args([
                "delete-generic-password",
                "-s",
                KEYCHAIN_SERVICE,
                "-a",
                account,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        Ok(())
    }

    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("secret-tool")
            .args(["clear", "service", KEYCHAIN_SERVICE, "account", account])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let target = format!("{KEYCHAIN_SERVICE}:{account}");
        let script = r#"
$ErrorActionPreference = 'Stop'
$Target = $env:BATON_CRED_TARGET
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class BatonCredDel {
    [DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    public static extern bool CredDeleteW(string target, uint type, uint flags);
}
"@
[void][BatonCredDel]::CredDeleteW($Target, 1, 0)
"#;
        let _ = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                script,
            ])
            .env("BATON_CRED_TARGET", &target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Ok(())
    }
}

/// Sanitize a workflow graph for safe sharing/export:
/// 1. Scans all node fields (recursively into inline subflows) and strips leaked API keys / tokens / private keys.
/// 2. Normalizes host-specific absolute paths into portable `${WORKSPACE}` relative variables.
pub fn sanitize_workflow_for_export(
    wf: &WorkflowGraph,
    workspace_hint: Option<&str>,
) -> (WorkflowGraph, ExportSanitizationReport) {
    let mut cleaned = wf.clone();
    let mut report = ExportSanitizationReport::default();
    let roots = collect_workspace_roots(&cleaned, workspace_hint);
    let mut seen_findings = HashSet::new();

    sanitize_graph_recursive(&mut cleaned, &roots, &mut report, &mut seen_findings);
    (cleaned, report)
}

fn collect_workspace_roots(wf: &WorkflowGraph, workspace_hint: Option<&str>) -> Vec<String> {
    let mut roots = Vec::new();
    if let Some(hint) = workspace_hint.map(str::trim).filter(|s| !s.is_empty()) {
        roots.push(trim_trailing_sep(hint));
    }
    if let Ok(env_ws) = std::env::var("BATON_WORKSPACE") {
        let trimmed = trim_trailing_sep(env_ws.trim());
        if !trimmed.is_empty() && !roots.contains(&trimmed) {
            roots.push(trimmed);
        }
    }
    collect_graph_path_roots(wf, &mut roots);
    // Longest paths first so nested roots match before parent roots.
    roots.sort_by(|a, b| b.len().cmp(&a.len()));
    roots.dedup();
    roots
}

fn collect_graph_path_roots(wf: &WorkflowGraph, roots: &mut Vec<String>) {
    for node in &wf.nodes {
        if let Some(wd) = node.config.sandbox_workdir.as_deref() {
            let trimmed = trim_trailing_sep(wd.trim());
            if is_absolute_host_path(&trimmed) && !roots.contains(&trimmed) {
                roots.push(trimmed);
            }
        }
        if let Some(repo) = node.config.git_repo_path.as_deref() {
            let trimmed = trim_trailing_sep(repo.trim());
            if is_absolute_host_path(&trimmed) && !roots.contains(&trimmed) {
                roots.push(trimmed);
            }
        }
        for att in &node.config.attachments {
            if let Some(sp) = att.source_path.as_deref() {
                let trimmed = trim_trailing_sep(sp.trim());
                if is_absolute_host_path(&trimmed) && !roots.contains(&trimmed) {
                    roots.push(trimmed);
                }
            }
        }
        if let Some(sub) = &node.config.subflow_inline_graph {
            collect_graph_path_roots(sub, roots);
        }
    }
}

fn trim_trailing_sep(path: &str) -> String {
    path.trim_end_matches(['/', '\\']).to_string()
}

fn is_absolute_host_path(s: &str) -> bool {
    if s.starts_with("${") {
        return false;
    }
    s.starts_with("/Users/")
        || s.starts_with("/home/")
        || s.starts_with("/root/")
        || s.starts_with("/opt/")
        || s.starts_with("/var/")
        || (s.len() >= 3
            && s.as_bytes()[0].is_ascii_alphabetic()
            && s.as_bytes()[1] == b':'
            && (s.as_bytes()[2] == b'\\' || s.as_bytes()[2] == b'/'))
}

fn sanitize_graph_recursive(
    wf: &mut WorkflowGraph,
    roots: &[String],
    report: &mut ExportSanitizationReport,
    seen: &mut HashSet<String>,
) {
    sanitize_field(&mut wf.name, "workflow.name", roots, report, seen);
    sanitize_field(&mut wf.description, "workflow.description", roots, report, seen);
    for node in &mut wf.nodes {
        let nid = node.id.clone();
        sanitize_field(&mut node.label, &format!("{nid}.label"), roots, report, seen);
        if let Some(schema) = node.config.output_schema.as_mut() {
            sanitize_field(schema, &format!("{nid}.output_schema"), roots, report, seen);
        }
        for route in &mut node.config.routes {
            sanitize_field(&mut route.label, &format!("{nid}.route_label"), roots, report, seen);
            sanitize_field(&mut route.keyword_pattern, &format!("{nid}.route_pattern"), roots, report, seen);
        }
        sanitize_field(&mut node.config.input_text, &format!("{nid}.input_text"), roots, report, seen);
        sanitize_field(&mut node.config.system_prompt, &format!("{nid}.system_prompt"), roots, report, seen);
        sanitize_field(&mut node.config.user_template, &format!("{nid}.user_template"), roots, report, seen);
        sanitize_field(&mut node.config.code_template, &format!("{nid}.code_template"), roots, report, seen);
        sanitize_field(&mut node.config.review_criteria, &format!("{nid}.review_criteria"), roots, report, seen);
        sanitize_field(&mut node.config.hitl_instructions, &format!("{nid}.hitl_instructions"), roots, report, seen);

        for g in &mut node.config.guardrails {
            sanitize_field(g, &format!("{nid}.guardrails"), roots, report, seen);
        }
        for ex in &mut node.config.few_shot_examples {
            sanitize_field(&mut ex.input, &format!("{nid}.few_shot_examples"), roots, report, seen);
            sanitize_field(&mut ex.output, &format!("{nid}.few_shot_examples"), roots, report, seen);
        }
        for ver in &mut node.config.prompt_versions {
            sanitize_field(&mut ver.label, &format!("{nid}.prompt_versions"), roots, report, seen);
            for guard in &mut ver.guardrails {
                sanitize_field(guard, &format!("{nid}.prompt_versions"), roots, report, seen);
            }
            sanitize_field(&mut ver.system_prompt, &format!("{nid}.prompt_versions"), roots, report, seen);
            sanitize_field(&mut ver.user_template, &format!("{nid}.prompt_versions"), roots, report, seen);
        }
        if let Some(cmd) = node.config.sandbox_command.as_mut() {
            sanitize_field(cmd, &format!("{nid}.sandbox_command"), roots, report, seen);
        }
        if let Some(wd) = node.config.sandbox_workdir.as_mut() {
            sanitize_field(wd, &format!("{nid}.sandbox_workdir"), roots, report, seen);
        }
        if let Some(repo) = node.config.git_repo_path.as_mut() {
            sanitize_field(repo, &format!("{nid}.git_repo_path"), roots, report, seen);
        }
        if let Some(ep) = node.config.tool_endpoint.as_mut() {
            sanitize_field(ep, &format!("{nid}.tool_endpoint"), roots, report, seen);
        }
        if let Some(args) = node.config.tool_args_json.as_mut() {
            sanitize_field(args, &format!("{nid}.tool_args_json"), roots, report, seen);
        }
        if let Some(mcp_cmd) = node.config.mcp_command.as_mut() {
            sanitize_field(mcp_cmd, &format!("{nid}.mcp_command"), roots, report, seen);
        }
        for arg in &mut node.config.mcp_args {
            sanitize_field(arg, &format!("{nid}.mcp_args"), roots, report, seen);
        }
        for att in &mut node.config.attachments {
            sanitize_field(&mut att.name, &format!("{nid}.attachments.name"), roots, report, seen);
            sanitize_field(&mut att.content_text, &format!("{nid}.attachments"), roots, report, seen);
            if let Some(sp) = att.source_path.as_mut() {
                sanitize_field(sp, &format!("{nid}.attachments.source_path"), roots, report, seen);
            }
        }
        if let Some(sub) = node.config.subflow_inline_graph.as_deref_mut() {
            sanitize_graph_recursive(sub, roots, report, seen);
        }
    }
}

fn sanitize_field(
    value: &mut String,
    field_label: &str,
    roots: &[String],
    report: &mut ExportSanitizationReport,
    seen: &mut HashSet<String>,
) {
    if value.is_empty() {
        return;
    }
    let (after_secrets, sec_hits) = scrub_secrets_text(value);
    if sec_hits > 0 {
        report.redacted_secrets += sec_hits;
        let msg = format!("已脱敏 `{field_label}` 中的 {sec_hits} 处敏感凭证");
        if seen.insert(msg.clone()) {
            report.findings.push(msg);
        }
    }
    let (after_paths, path_hits) = normalize_paths_text(&after_secrets, roots);
    if path_hits > 0 {
        report.normalized_paths += path_hits;
        let msg = format!("已将 `{field_label}` 中的 {path_hits} 处本机路径规范化为 ${{WORKSPACE}}");
        if seen.insert(msg.clone()) {
            report.findings.push(msg);
        }
    }
    *value = after_paths;
}

/// Scrub common API keys, access tokens, and private keys from arbitrary text.
pub fn scrub_secrets_text(input: &str) -> (String, usize) {
    let mut text = input.to_string();
    let mut hits = 0usize;

    let rules: &[(&str, &str)] = &[
        (
            r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
            "[REDACTED_PRIVATE_KEY]",
        ),
        (r"sk-ant-[A-Za-z0-9_-]{16,}", "${ANTHROPIC_API_KEY}"),
        (r"sk-(?:proj-)?[A-Za-z0-9_-]{20,}", "${OPENAI_API_KEY}"),
        (r"AIza[0-9A-Za-z_-]{25,}", "${GEMINI_API_KEY}"),
        (r"gh[pousr]_[A-Za-z0-9]{20,}", "${GITHUB_TOKEN}"),
        (r"github_pat_[A-Za-z0-9_]{20,}", "${GITHUB_TOKEN}"),
        (r"AKIA[0-9A-Z]{16}", "${AWS_ACCESS_KEY_ID}"),
    ];

    for (pattern, replacement) in rules {
        let Ok(re) = Regex::new(pattern) else {
            continue;
        };
        let count = re.find_iter(&text).count();
        if count > 0 {
            hits += count;
            text = re.replace_all(&text, regex::NoExpand(*replacement)).into_owned();
        }
    }

    // Bearer tokens (skip already-templated `${...}` values)
    let bearer_re = Regex::new(r#"(?i)(Bearer\s+)([^\s"',;]{16,})"#).expect("valid bearer regex");
    text = bearer_re
        .replace_all(&text, |caps: &Captures| {
            let val = &caps[2];
            if val.starts_with("${") && val.ends_with('}') {
                caps[0].to_string()
            } else {
                hits += 1;
                format!("{}${{API_TOKEN}}", &caps[1])
            }
        })
        .into_owned();

    // Key/token query or JSON assignments (skip already-templated `${...}` values)
    let kv_re = Regex::new(
        r#"(?i)((?:api[_-]?key|access[_-]?token|auth[_-]?token|secret[_-]?key)["']?\s*[:=]\s*["']?)([^\s"'&;,]{16,})(["']?)"#,
    )
    .expect("valid kv secret regex");
    text = kv_re
        .replace_all(&text, |caps: &Captures| {
            let val = &caps[2];
            if val.starts_with("${") && val.ends_with('}') {
                caps[0].to_string()
            } else {
                hits += 1;
                format!("{}${{API_KEY}}{}", &caps[1], &caps[3])
            }
        })
        .into_owned();

    (text, hits)
}

/// Normalize local host absolute paths into `${WORKSPACE}` relative variables.
pub fn normalize_paths_text(input: &str, workspace_roots: &[String]) -> (String, usize) {
    let mut text = input.to_string();
    let mut hits = 0usize;

    // 1. Exact workspace root replacements (both native separators and forward-slash variants).
    for root in workspace_roots {
        if root.len() < 4 {
            continue;
        }
        let slash_root = root.replace('\\', "/");
        for candidate in [root.as_str(), slash_root.as_str()] {
            if candidate.len() < 4 || !text.contains(candidate) {
                continue;
            }
            let count = text.matches(candidate).count();
            if count > 0 {
                hits += count;
                text = text.replace(candidate, "${WORKSPACE}");
            }
        }
    }

    // 2. Host home directory fallback (`/Users/<name>`, `/home/<name>`, `C:\Users\<name>`).
    let home_patterns = [
        r"(?:/Users/[A-Za-z0-9._-]+|/home/[A-Za-z0-9._-]+)",
        r"[A-Za-z]:\\Users\\[A-Za-z0-9._-]+",
        r"[A-Za-z]:/Users/[A-Za-z0-9._-]+",
    ];
    for pat in home_patterns {
        let Ok(re) = Regex::new(pat) else { continue };
        let count = re.find_iter(&text).count();
        if count > 0 {
            hits += count;
            text = re.replace_all(&text, regex::NoExpand("${WORKSPACE}")).into_owned();
        }
    }

    // Normalize `${WORKSPACE}\foo\bar` -> `${WORKSPACE}/foo/bar`
    if text.contains("${WORKSPACE}\\") {
        let ws_backslash = Regex::new(r#"\$\{WORKSPACE\}(?:\\[^\s"'`,;)]+)+"#).unwrap();
        text = ws_backslash
            .replace_all(&text, |caps: &Captures| caps[0].replace('\\', "/"))
            .into_owned();
    }

    (text, hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use baton_schema::{AttachmentKind, InputAttachment, NodeConfig, NodeKind, Position, WorkflowNode};

    #[test]
    fn resolves_env_placeholders_without_touching_plain_strings() {
        std::env::set_var("BATON_TEST_SECRET_KEY", "sk-test-resolved-999");
        assert!(is_pure_env_placeholder("${BATON_TEST_SECRET_KEY}"));
        assert!(!is_pure_env_placeholder("sk-raw-123"));
        assert_eq!(
            resolve_secret_value("${BATON_TEST_SECRET_KEY}").unwrap(),
            "sk-test-resolved-999"
        );
        assert_eq!(
            resolve_env_placeholders("https://proxy.local/${BATON_TEST_SECRET_KEY}"),
            "https://proxy.local/sk-test-resolved-999"
        );
        assert!(resolve_secret_value("${BATON_UNSET_VAR_XYZ_404}").is_err());
        std::env::remove_var("BATON_TEST_SECRET_KEY");
    }

    #[test]
    fn sanitizes_credentials_and_host_paths_on_export() {
        let mut wf: WorkflowGraph = serde_json::from_value(serde_json::json!({
            "id": "wf-share",
            "name": "Shareable",
            "description": "Uses /Users/alice/projects/myrepo",
            "nodes": [],
            "edges": [],
            "max_budget_usd": 2.0,
            "created_at": "2026-01-01T00:00:00Z",
            "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        wf.nodes = vec![
                WorkflowNode {
                    id: "in1".into(),
                    label: "Input".into(),
                    kind: NodeKind::Input,
                    domain_tag: "input".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        input_text: "OpenAI key sk-proj-abcdefghijklmnopqrstuvwxyz1234 and GH ghp_1234567890abcdefghijklmno".into(),
                        attachments: vec![InputAttachment {
                            id: "a1".into(),
                            name: "repo".into(),
                            kind: AttachmentKind::CodeDirectory,
                            mime_type: "text/plain".into(),
                            content_text: "Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.payload.sig".into(),
                            base64_data: None,
                            token_estimate: 10,
                            source_path: Some("/Users/alice/projects/myrepo".into()),
                        }],
                        ..Default::default()
                    },
                },
                WorkflowNode {
                    id: "sb1".into(),
                    label: "Sandbox".into(),
                    kind: NodeKind::CodeSandbox,
                    domain_tag: "sandbox".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        sandbox_workdir: Some(r"C:\Users\alice\work\demo".into()),
                        sandbox_command: Some(r"python C:\Users\alice\work\demo\run.py".into()),
                        tool_endpoint: Some("https://api.example.com?api_key=supersecretvalue123456".into()),
                        ..Default::default()
                    },
                },
            ];

        let (clean, report) = sanitize_workflow_for_export(&wf, Some("/Users/alice/projects/myrepo"));
        assert!(report.redacted_secrets >= 4, "report={report:?}");
        assert!(report.normalized_paths >= 4, "report={report:?}");
        assert!(!clean.nodes[0].config.input_text.contains("sk-proj-"));
        assert!(clean.nodes[0].config.input_text.contains("${OPENAI_API_KEY}"));
        assert!(clean.nodes[0].config.input_text.contains("${GITHUB_TOKEN}"));
        assert_eq!(
            clean.nodes[0].config.attachments[0].source_path.as_deref(),
            Some("${WORKSPACE}")
        );
        assert_eq!(clean.description, "Uses ${WORKSPACE}");
        assert_eq!(
            clean.nodes[1].config.sandbox_workdir.as_deref(),
            Some("${WORKSPACE}")
        );
        assert_eq!(
            clean.nodes[1].config.sandbox_command.as_deref(),
            Some("python ${WORKSPACE}/run.py")
        );
        assert!(!clean.nodes[1]
            .config
            .tool_endpoint
            .as_deref()
            .unwrap()
            .contains("supersecretvalue123456"));
    }

    #[test]
    fn sanitizes_quoted_json_without_breaking_delimiters() {
        let input = r#"{"api_key":"abcdefghijklmnopqrst","auth":"Bearer abcdefghijklmnopqrst","path":"ok"}"#;
        let (redacted, hits) = scrub_secrets_text(input);
        let parsed: serde_json::Value = serde_json::from_str(&redacted).unwrap();
        assert_eq!(parsed["api_key"], "${API_KEY}");
        assert_eq!(parsed["auth"], "Bearer ${API_TOKEN}");
        assert_eq!(parsed["path"], "ok");
        assert_eq!(hits, 2);
        assert_eq!(scrub_secrets_text(&redacted), (redacted, 0));
        let err = resolve_secret_value("prefix-${BATON_UNSET_VAR_XYZ_404}").unwrap_err();
        assert!(!err.to_string().contains("prefix-"));
    }

    #[test]
    fn preserves_env_placeholder_without_keychain_write() {
        let (stored, in_kc) = store_provider_secret("relay-openai", "${OPENAI_API_KEY}");
        assert_eq!(stored, "${OPENAI_API_KEY}");
        assert!(!in_kc);
    }
}
