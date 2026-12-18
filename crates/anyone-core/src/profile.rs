//! Launch preset editing. Parsing and previewing do not access the runtime.

use crate::{
    agents::{AgentKind, launch_args, reserved_environment_key},
    store::{LaunchOptions, LaunchProfile, ProfileFields},
};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Field {
    Name,
    Model,
    Effort,
    ExtraArgs,
    ExtraEnv,
    OptionAsAlt,
}

#[derive(Debug)]
pub struct FieldError {
    pub field: Field,
    pub reason: String,
}

/// The preset to start when the requested agent kind has no default: the
/// Claude default, otherwise the first default by sort order and ID. Takes
/// `(id, agent_kind, sort_order)` of default presets only.
pub(crate) fn fallback_default<'a>(
    defaults: impl Iterator<Item = (i64, &'a str, i64)> + Clone,
) -> Option<i64> {
    defaults
        .clone()
        .find(|&(_, kind, _)| kind == AgentKind::Claude.as_str())
        .or_else(|| defaults.min_by_key(|&(id, _, order)| (order, id)))
        .map(|(id, _, _)| id)
}

/// Shown when a preset or form names an agent kind the core does not know.
pub(crate) const UNKNOWN_KIND: &str = "无法识别 Agent 类型。";

pub(crate) const KINDS: [AgentKind; 5] = [
    AgentKind::Claude,
    AgentKind::Codex,
    AgentKind::Agy,
    AgentKind::Pi,
    AgentKind::Shell,
];

pub(crate) fn blank(kind: AgentKind) -> ProfileFields {
    ProfileFields {
        agent_kind: kind.as_str().into(),
        name: String::new(),
        launch: LaunchOptions {
            model: None,
            effort: None,
            extra_args_json: "[]".into(),
            extra_env_json: "{}".into(),
            option_as_alt: "true".into(),
        },
        is_default: false,
        sort_order: 0,
    }
}

pub(crate) fn validate(
    kind: AgentKind,
    values: [(Field, &str); 6],
) -> (ProfileFields, Vec<FieldError>) {
    let mut fields = blank(kind);
    let errors = values
        .into_iter()
        .filter_map(|(field, value)| apply(kind, &mut fields, field, value).err())
        .collect();
    (fields, errors)
}

pub(crate) fn apply(
    kind: AgentKind,
    fields: &mut ProfileFields,
    field: Field,
    value: &str,
) -> Result<(), FieldError> {
    let error = |reason: &str| FieldError {
        field,
        reason: reason.into(),
    };
    match field {
        Field::Name => {
            let name = value.trim();
            if name.is_empty() {
                return Err(error("请输入名称。"));
            }
            if name.chars().count() > 40 {
                return Err(error("名称最多 40 个字符。"));
            }
            if name.contains(['\0', '\r', '\n']) {
                return Err(error("名称须为一行，且不能含 NUL 字符。"));
            }
            fields.name = name.into();
        }
        Field::Model | Field::Effort | Field::ExtraArgs if kind == AgentKind::Shell => (),
        Field::Model | Field::Effort if value.starts_with('-') => {
            return Err(error("模型和思考档位不能以连字符开头。"));
        }
        Field::Model => {
            if value.len() > 128
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._/:@+-".contains(&c))
            {
                return Err(error(
                    "模型最多 128 个字符，仅可用英文字母、数字和 . _ / : @ + -。",
                ));
            }
            fields.launch.model = nonempty(value);
        }
        Field::Effort => {
            if value.len() > 32
                || !value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            {
                return Err(error(
                    "思考档位最多 32 个字符，仅可用英文字母、数字和 _ -。",
                ));
            }
            fields.launch.effort = nonempty(value);
        }
        Field::ExtraArgs => {
            let args = parse_args(value).map_err(error)?;
            if let Some(flag) = inline_credential(kind, &args) {
                return Err(error(&format!(
                    "参数「{flag}」会把密钥放进启动命令，请在「环境变量」中设置该提供方的密钥变量。"
                )));
            }
            if let Some((flag, reason)) = unsupported_argument(kind, &args) {
                return Err(error(&format!("参数「{flag}」{reason}")));
            }
            if let Some(flag) = identity_argument(kind, &args) {
                return Err(FieldError {
                    field,
                    reason: format!("参数「{flag}」会干扰 anyOne 管理会话身份。"),
                });
            }
            fields.launch.extra_args_json = serde_json::to_string(&args).unwrap();
        }
        Field::ExtraEnv => {
            let vars =
                parse_environment(kind, value).map_err(|reason| FieldError { field, reason })?;
            fields.launch.extra_env_json = serde_json::to_string(&vars).unwrap();
        }
        Field::OptionAsAlt => {
            if !matches!(value, "true" | "left" | "right" | "false") {
                return Err(error("请选择两侧、仅左侧、仅右侧或关闭。"));
            }
            fields.launch.option_as_alt = value.into();
        }
    }
    Ok(())
}

fn nonempty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.into())
}

pub(crate) fn preview(kind: AgentKind, launch: &LaunchOptions) -> String {
    let (options, extra) = launch_args(kind, launch).expect("validated launch options");
    let cli = if kind == AgentKind::Shell {
        "$SHELL"
    } else {
        kind.as_str()
    };
    let args = format_args(options.iter().chain(&extra).map(String::as_str));
    if args.is_empty() {
        cli.into()
    } else {
        format!("{cli} {args}")
    }
}

pub(crate) fn parse_args(input: &str) -> Result<Vec<String>, &'static str> {
    if input.contains('\0') {
        return Err("额外参数不能含 NUL 字符。");
    }
    let mut args = Vec::new();
    let mut token = None::<String>;
    let mut quote = None;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, ' ' | '\t' | '\n') => {
                args.extend(token.take());
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                token.get_or_insert_default();
            }
            (Some(q), c) if q == c => quote = None,
            (None | Some('"'), '\\') => {
                let next = chars
                    .peek()
                    .copied()
                    .ok_or("行末的反斜杠缺少被转义的字符。")?;
                if next == '\n' {
                    chars.next();
                } else if quote.is_none() || matches!(next, '$' | '\u{60}' | '"' | '\\') {
                    token.get_or_insert_default().push(next);
                    chars.next();
                } else {
                    token.get_or_insert_default().push(c);
                }
            }
            _ => token.get_or_insert_default().push(c),
        }
    }
    match quote {
        Some('\'') => return Err("单引号未闭合。"),
        Some(_) => return Err("双引号未闭合。"),
        None => (),
    }
    args.extend(token);
    Ok(args)
}

fn format_args<'a>(args: impl IntoIterator<Item = &'a str>) -> String {
    args.into_iter()
        .map(|arg| {
            if !arg.is_empty()
                && arg
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_./:@+-,=%".contains(&c))
            {
                arg.to_owned()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// Identity-related switches from each CLI's help.
const IDENTITY_FLAGS: &[(AgentKind, &[&str])] = &[
    (
        AgentKind::Claude,
        &[
            "--session-id",
            "--resume",
            "-r",
            "--continue",
            "-c",
            "--fork-session",
            "--from-pr",
            "--teleport",
            "--no-session-persistence",
        ],
    ),
    (
        AgentKind::Agy,
        &["--conversation", "--resume", "-r", "--continue", "-c"],
    ),
    (
        AgentKind::Pi,
        &[
            "--session-id",
            "--session",
            "--resume",
            "-r",
            "--continue",
            "-c",
            "--fork",
            "--no-session",
        ],
    ),
];

const REMOTE_OPTIONS: &[(AgentKind, &[&str])] = &[
    (AgentKind::Claude, &["--cloud", "--environment"]),
    (
        AgentKind::Codex,
        &["--remote", "--remote-auth-token-env", "--cloud", "--env"],
    ),
    (AgentKind::Agy, &["--remote-agent"]),
];

const CODEX_SUBCOMMANDS: &[&str] = &[
    "agents",
    "exec",
    "e",
    "review",
    "login",
    "logout",
    "mcp",
    "plugin",
    "app-server",
    "remote-control",
    "app",
    "completion",
    "update",
    "doctor",
    "sandbox",
    "debug",
    "resume",
    "queue",
    "archive",
    "delete",
    "migrate-rollouts",
    "migrate-nfs-db",
    "unarchive",
    "fork",
    "exec-server",
    "features",
    "help",
];

// Recognize option values so that e.g. "--model resume" remains a model.
const CODEX_VALUE_OPTIONS: &[&str] = &[
    "-c",
    "--config",
    "--enable",
    "--disable",
    "-m",
    "--model",
    "--local-provider",
    "-p",
    "--profile",
    "-s",
    "--sandbox",
    "-C",
    "--cd",
    "--add-dir",
    "-a",
    "--ask-for-approval",
];

fn option_matches(kind: AgentKind, arg: &str, flag: &str) -> bool {
    let name = arg.split_once('=').map_or(arg, |(name, _)| name);
    if kind == AgentKind::Agy {
        name.starts_with('-') && name.trim_start_matches('-') == flag.trim_start_matches('-')
    } else {
        name == flag
    }
}

fn inline_credential(kind: AgentKind, args: &[String]) -> Option<&'static str> {
    let flags: &[&str] = match kind {
        AgentKind::Pi => &["--api-key"],
        _ => &[],
    };
    flags.iter().copied().find(|flag| {
        args.iter()
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| option_matches(kind, arg, flag))
    })
}

fn unsupported_argument(kind: AgentKind, args: &[String]) -> Option<(&'static str, &'static str)> {
    let has_option = |flag| {
        args.iter()
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| option_matches(kind, arg, flag))
    };
    if let Some((_, flags)) = REMOTE_OPTIONS.iter().find(|(agent, _)| *agent == kind)
        && let Some(flag) = flags.iter().copied().find(|flag| has_option(*flag))
    {
        return Some((flag, "用于远程会话，anyOne 目前只支持本机托管的会话。"));
    }
    match kind {
        AgentKind::Claude => ["--bg", "--background"]
            .into_iter()
            .find(|flag| has_option(*flag))
            .map(|flag| (flag, "会把会话移出 anyOne 托管的终端。")),
        AgentKind::Pi if has_option("--agent-dir") => Some((
            "--agent-dir",
            "会更改 anyOne 查找转录的目录，请改在「环境变量」中设置 PI_CODING_AGENT_DIR。",
        )),
        AgentKind::Pi if has_option("--session-dir") => Some((
            "--session-dir",
            "会更改会话和转录的存放目录，anyOne 无法在该目录跟踪或恢复会话。",
        )),
        _ => None,
    }
}

fn identity_argument(kind: AgentKind, args: &[String]) -> Option<&'static str> {
    if kind == AgentKind::Codex {
        let mut args = args.iter().map(String::as_str).peekable();
        while let Some(arg) = args.next() {
            if arg == "--" {
                break;
            }
            if matches!(arg, "--image" | "-i") {
                // The spaced option consumes multiple values. An attached value
                // (including --image=...) leaves the next token for parsing.
                while args
                    .next_if(|word| !word.starts_with('-') || *word == "-")
                    .is_some()
                {}
            } else if CODEX_VALUE_OPTIONS.contains(&arg) {
                args.next();
            } else if let Some(command) =
                CODEX_SUBCOMMANDS.iter().copied().find(|&name| name == arg)
            {
                return Some(command);
            }
        }
        return None;
    }
    // These CLIs receive the host-supplied identity options after user args.
    if args.iter().any(|arg| arg == "--") {
        return Some("--");
    }
    let flags = IDENTITY_FLAGS.iter().find(|(agent, _)| *agent == kind)?.1;
    for arg in args {
        let name = arg.split_once('=').map_or(arg.as_str(), |(flag, _)| flag);
        for &flag in flags {
            if option_matches(kind, arg, flag)
                || (kind == AgentKind::Claude
                    && flag.len() == 2
                    && name
                        .strip_prefix('-')
                        .is_some_and(|short| short.trim_start_matches('p').starts_with(&flag[1..])))
            {
                return Some(flag);
            }
        }
    }
    None
}

fn parse_environment(kind: AgentKind, input: &str) -> Result<BTreeMap<&str, &str>, String> {
    let mut vars = BTreeMap::new();
    for (index, line) in input.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let n = index + 1;
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("第 {n} 行须使用 KEY=VALUE 格式。"));
        };
        let mut chars = key.bytes();
        if !chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
            || !chars.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(format!(
                "第 {n} 行的变量名无效，须用英文字母或下划线开头，后续可含数字。"
            ));
        }
        if reserved_environment_key(key) {
            return Err(format!(
                "第 {n} 行的变量名 {key} 由 anyOne 管理，不能覆盖。"
            ));
        }
        if kind == AgentKind::Pi && key == "PI_CODING_AGENT_SESSION_DIR" {
            return Err(format!(
                "第 {n} 行的变量名 {key} 会更改会话和转录的存放目录，anyOne 无法在该目录跟踪或恢复会话。"
            ));
        }
        if value.contains(['\r', '\0']) {
            return Err(format!("第 {n} 行的值不能含换行或 NUL 字符。"));
        }
        if vars.insert(key, value).is_some() {
            return Err(format!("第 {n} 行重复定义了变量 {key}。"));
        }
    }
    Ok(vars)
}

pub(crate) fn args_text(launch: &LaunchOptions) -> Option<String> {
    let args: Vec<String> = serde_json::from_str(&launch.extra_args_json).ok()?;
    Some(format_args(args.iter().map(String::as_str)))
}

pub(crate) fn env_text(launch: &LaunchOptions) -> Option<String> {
    let vars: BTreeMap<String, String> = serde_json::from_str(&launch.extra_env_json).ok()?;
    Some(format_environment(vars))
}

fn format_environment(vars: BTreeMap<String, String>) -> String {
    vars.into_iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

// agy encodes the level in each model ID. This list feeds both editors (§9).
const AGY_VARIANTS: &[&str] = &[
    "gemini-4-neon-low",
    "gemini-4-neon-medium",
    "gemini-4-neon-high",
    "gemini-4-neon-xhigh",
    "gemini-4-carbon-low",
    "gemini-4-carbon-medium",
    "gemini-4-carbon-high",
    "gemini-4-hydrogen-low",
    "gemini-4-hydrogen-medium",
    "gemini-4-hydrogen-high",
    "gemini-4-hydrogen-xhigh",
];

/// Built-in model suggestions for the launch editors, shown after the models
/// of local presets. Any valid model ID can still be typed (§9).
pub(crate) fn model_suggestions(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Claude => &["opus", "sonnet", "fable", "haiku"],
        AgentKind::Codex => &["gpt-6.2-sol", "gpt-6.2-astra"],
        AgentKind::Agy => AGY_VARIANTS,
        AgentKind::Pi => &["openai-codex/gpt-6.2-sol", "openai-codex/gpt-6.2-astra"],
        AgentKind::Shell => &[],
    }
}

/// Built-in effort suggestions. Validation accepts other values too, so this
/// list only shapes the menus.
pub(crate) fn effort_suggestions(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Claude => &["low", "medium", "high", "xhigh", "max"],
        AgentKind::Codex => &["low", "medium", "high", "xhigh", "max", "ultra"],
        AgentKind::Agy => &["none", "low", "medium", "high", "xhigh", "max"],
        AgentKind::Pi => &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
        AgentKind::Shell => &[],
    }
}

fn variant(kind: AgentKind, model: &str) -> bool {
    kind == AgentKind::Agy && AGY_VARIANTS.contains(&model)
}

fn extra_args(launch: &LaunchOptions) -> Result<Vec<String>, FieldError> {
    serde_json::from_str(&launch.extra_args_json).map_err(|_| FieldError {
        field: Field::ExtraArgs,
        reason: "预设的额外参数格式无效。".into(),
    })
}

/// Preset edits are atomic. Editing a level on a known variant changes the
/// model ID instead of persisting a contradictory second launch flag.
pub(crate) fn edit(
    kind: AgentKind,
    fields: &mut ProfileFields,
    field: Field,
    value: &str,
) -> Result<(), FieldError> {
    apply(kind, fields, field, value)?;
    if !matches!(field, Field::Model | Field::Effort | Field::ExtraArgs) {
        return Ok(());
    }
    let launch = &mut fields.launch;
    let model = launch.model.as_deref().unwrap_or_default();
    if !variant(kind, model) {
        return Ok(());
    }
    let error = |reason: &str| FieldError {
        field,
        reason: reason.into(),
    };
    let args = extra_args(launch)?;
    if overrides_field(kind, Field::Model, &args) {
        return Err(error("模型已包含档位，请移除额外参数中的 --model。"));
    }
    if overrides_field(kind, Field::Effort, &args) {
        return Err(error("模型已包含档位，请移除额外参数中的 --effort。"));
    }
    if field == Field::Effort && !value.is_empty() {
        let Some((family, _)) = model.rsplit_once('-') else {
            return Ok(());
        };
        let next = format!("{family}-{value}");
        if !variant(kind, &next) {
            return Err(error("此模型没有该思考档位，请从列表中选择。"));
        }
        launch.model = Some(next);
    }
    if field != Field::ExtraArgs {
        launch.effort = None;
    }
    Ok(())
}

/// Resolve a one-off choice on a copy. Snapshot insertion and later recovery
/// use the same arguments as a session created directly from a saved preset.
pub(crate) fn for_session(
    preset: &LaunchProfile,
    model: &str,
    effort: &str,
) -> Result<LaunchProfile, FieldError> {
    let kind = AgentKind::parse(&preset.fields.agent_kind).ok_or_else(|| FieldError {
        field: Field::Name,
        reason: UNKNOWN_KIND.into(),
    })?;
    let mut picked = preset.clone();
    apply_pick(kind, &mut picked.fields, model, effort)?;
    Ok(picked)
}

/// Also used by the synchronous picker preview before submitting any command.
pub(crate) fn apply_pick(
    kind: AgentKind,
    fields: &mut ProfileFields,
    model: &str,
    effort: &str,
) -> Result<(), FieldError> {
    let changed_model = fields.launch.model.as_deref().unwrap_or_default() != model;
    let changed_effort = fields.launch.effort.as_deref().unwrap_or_default() != effort;
    if !changed_model && !changed_effort {
        return Ok(());
    }
    let args = extra_args(&fields.launch)?;
    let encoded = variant(kind, model);
    if encoded && !effort.is_empty() {
        return Err(FieldError {
            field: Field::Effort,
            reason: "模型已包含档位，请直接选择该模型的思考档位。".into(),
        });
    }
    for (field, changed, value) in [
        (Field::Model, changed_model || encoded, model),
        (Field::Effort, changed_effort || encoded, effort),
    ] {
        if !changed {
            continue;
        }
        let error = |reason: &str| FieldError {
            field,
            reason: reason.into(),
        };
        if kind == AgentKind::Shell {
            return Err(error("终端不接受模型和思考档位。"));
        }
        apply(kind, fields, field, value)?;
        if overrides_field(kind, field, &args) {
            return Err(error(if field == Field::Model {
                "额外参数已指定模型，请先在设置中移除对应参数。"
            } else {
                "额外参数已指定思考档位，请先在设置中移除对应参数。"
            }));
        }
    }
    Ok(())
}

fn overrides_field(kind: AgentKind, field: Field, args: &[String]) -> bool {
    let mut args = args
        .iter()
        .map(String::as_str)
        .take_while(|&arg| arg != "--");
    while let Some(arg) = args.next() {
        if kind == AgentKind::Codex {
            let config = if matches!(arg, "-c" | "--config") {
                args.next()
            } else {
                arg.strip_prefix("--config=")
                    .or_else(|| arg.strip_prefix("-c").map(|v| v.trim_start_matches('=')))
            };
            if let Some(value) = config {
                let key = if field == Field::Model {
                    "model"
                } else {
                    "model_reasoning_effort"
                };
                if value
                    .split_once('=')
                    .is_some_and(|(name, _)| name.trim().trim_matches(['\'', '"']) == key)
                {
                    return true;
                }
                continue;
            }
            if field == Field::Model && arg.starts_with("-m") {
                return true;
            }
        }
        let flag = match (kind, field) {
            (_, Field::Model) => "--model",
            (AgentKind::Pi, _) => "--thinking",
            _ => "--effort",
        };
        if option_matches(kind, arg, flag) {
            return true;
        }
    }
    false
}

pub(crate) fn validate_copy(kind: AgentKind, fields: &mut ProfileFields) -> Result<(), FieldError> {
    let launch = &fields.launch;
    let raw_args = args_text(launch).ok_or_else(|| FieldError {
        field: Field::ExtraArgs,
        reason: "默认预设的额外参数格式无效。".into(),
    })?;
    let env_error = || FieldError {
        field: Field::ExtraEnv,
        reason: "默认预设的环境变量格式无效。".into(),
    };
    let vars: BTreeMap<String, String> =
        serde_json::from_str(&launch.extra_env_json).map_err(|_| env_error())?;
    if vars
        .values()
        .any(|value| value.contains(['\n', '\r', '\0']))
    {
        return Err(env_error());
    }
    let raw_env = format_environment(vars);
    let (validated, errors) = validate(
        kind,
        [
            (Field::Name, &fields.name),
            (Field::Model, launch.model.as_deref().unwrap_or_default()),
            (Field::Effort, launch.effort.as_deref().unwrap_or_default()),
            (Field::ExtraArgs, &raw_args),
            (Field::ExtraEnv, &raw_env),
            (Field::OptionAsAlt, &launch.option_as_alt),
        ],
    );
    if let Some(error) = errors.into_iter().next() {
        return Err(error);
    }
    fields.name = validated.name;
    fields.launch = validated.launch;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_kind_default_falls_back_to_claude_then_the_first_default() {
        // (id, kind, is_default, sort_order); mirrors the Swift picker table.
        let presets = [
            (1, "codex", false, 0),
            (2, "claude", true, 10),
            (3, "codex", true, 5),
            (4, "shell", true, 3),
            (5, "agy", true, 3),
        ];
        let pick = |agent: Option<&str>, ids: &[i64]| {
            let available = presets.iter().filter(|p| ids.contains(&p.0));
            let defaults = available.filter(|p| p.2).map(|p| (p.0, p.1, p.3));
            defaults
                .clone()
                .find(|p| Some(p.1) == agent)
                .map(|p| p.0)
                .or_else(|| fallback_default(defaults))
        };
        for (agent, ids, expected) in [
            (None, &[1, 2, 3, 4][..], Some(2)),
            (Some("codex"), &[1, 2, 3, 4], Some(3)),
            (Some("shell"), &[1, 2, 3, 4], Some(4)),
            (Some("pi"), &[1, 2, 3, 4], Some(2)),
            (Some("pi"), &[1, 3, 4], Some(4)),
            (Some("codex"), &[1], None),
            (Some("codex"), &[1, 2], Some(2)),
            (None, &[5, 4, 3], Some(4)),
            (Some("agy"), &[], None),
        ] {
            assert_eq!(pick(agent, ids), expected, "{agent:?} {ids:?}");
        }
    }

    #[test]
    fn suggestions_are_valid_launch_values_and_agy_models_encode_their_level() {
        for kind in KINDS {
            for model in model_suggestions(kind) {
                let mut fields = blank(kind);
                assert!(apply_pick(kind, &mut fields, model, "").is_ok(), "{model}");
            }
            for effort in effort_suggestions(kind) {
                let mut fields = blank(kind);
                assert!(
                    apply_pick(kind, &mut fields, "", effort).is_ok(),
                    "{effort}"
                );
            }
        }
        assert!(
            model_suggestions(AgentKind::Agy)
                .iter()
                .all(|m| variant(AgentKind::Agy, m))
        );
    }

    #[test]
    fn explicit_agy_variants_use_just_the_model_argument() {
        let kind = AgentKind::Agy;
        let mut fields = blank(kind);
        edit(kind, &mut fields, Field::Effort, "low").unwrap();
        edit(kind, &mut fields, Field::Model, "gemini-4-neon-high").unwrap();
        assert_eq!(
            preview(kind, &fields.launch),
            "agy --model gemini-4-neon-high"
        );
        edit(kind, &mut fields, Field::Effort, "xhigh").unwrap();
        assert_eq!(
            preview(kind, &fields.launch),
            "agy --model gemini-4-neon-xhigh"
        );
        assert!(edit(kind, &mut fields.clone(), Field::ExtraArgs, "--effort low").is_err());
        edit(kind, &mut fields, Field::Model, "gemini-4-carbon-high").unwrap();
        assert!(edit(kind, &mut fields.clone(), Field::Effort, "xhigh").is_err());
        assert!(apply_pick(kind, &mut fields.clone(), "gemini-4-neon-high", "low").is_err());
        apply(kind, &mut fields, Field::ExtraArgs, "-effort=low").unwrap();
        assert!(apply_pick(kind, &mut fields.clone(), "gemini-4-neon-high", "").is_err());
        // Merely opening an older preset or editing its name must not migrate it.
        let previous = fields.launch.clone();
        edit(kind, &mut fields, Field::Name, "legacy").unwrap();
        apply_pick(kind, &mut fields, "gemini-4-carbon-high", "").unwrap();
        assert!(previous == fields.launch);
    }

    #[test]
    fn one_time_choices_keep_original_options_and_reject_conflicting_flags() {
        for (kind, args, field) in [
            (
                AgentKind::Codex,
                "-c 'model_reasoning_effort = \"high\"'",
                Field::Effort,
            ),
            (AgentKind::Codex, "--config=model=sol", Field::Model),
            (AgentKind::Codex, "-mother", Field::Model),
            (AgentKind::Claude, "--model=opus", Field::Model),
            (AgentKind::Claude, "--effort high", Field::Effort),
            (AgentKind::Agy, "-model=other", Field::Model),
            (AgentKind::Pi, "--thinking minimal", Field::Effort),
        ] {
            let mut preset = LaunchProfile {
                id: 3,
                fields: blank(kind),
            };
            apply(kind, &mut preset.fields, Field::ExtraArgs, args).unwrap();
            let unchanged = for_session(&preset, "", "").unwrap();
            assert!(unchanged.fields.launch == preset.fields.launch);
            assert_eq!(
                for_session(&preset, "sol", "high").err().unwrap().field,
                field
            );
            assert!(preset.fields.launch.model.is_none());
        }
        let shell = LaunchProfile {
            id: 4,
            fields: blank(AgentKind::Shell),
        };
        assert!(for_session(&shell, "", "").is_ok());
        assert!(for_session(&shell, "opus", "").is_err());
        let preset = LaunchProfile {
            id: 1,
            fields: blank(AgentKind::Codex),
        };
        for (model, effort) in [("--help", ""), ("a b", ""), ("", "high\n--help")] {
            assert!(for_session(&preset, model, effort).is_err());
        }
    }

    #[test]
    fn posix_words_round_trip_without_expansion() {
        let args = [
            "flag",
            "has spaces",
            "tabs\tand\nnewlines",
            "single'quote",
            "double\"quote",
            "back\\slash",
            "",
            "中文",
            "$HOME",
            "*.rs",
            "$(subshell)",
            "a;b",
        ];
        assert_eq!(parse_args(&format_args(args)).unwrap(), args);
        assert_eq!(
            parse_args("plain\\ word 'a'\"b\" '' \"x\\q\\$y\\\"\" star* '$HOME' a\\\nb").unwrap(),
            ["plain word", "ab", "", "x\\q$y\"", "star*", "$HOME", "ab"]
        );
        assert_eq!(parse_args("'unfinished"), Err("单引号未闭合。"));
        assert_eq!(parse_args("\"unfinished"), Err("双引号未闭合。"));
        assert!(parse_args("trailing\\").is_err());
        assert!(parse_args("nul\0").is_err());
    }

    #[test]
    fn validates_each_editable_field() {
        let a128 = "A".repeat(128);
        let a129 = "A".repeat(129);
        let e32 = "e".repeat(32);
        let e33 = "e".repeat(33);
        let n40 = "名".repeat(40);
        let n41 = "名".repeat(41);
        let cases: [(Field, &[&str], &[&str]); 6] = [
            (
                Field::Name,
                &["  名称\t", &n40],
                &["", " \t", &n41, "na\0me", "a\nb"],
            ),
            (
                Field::Model,
                &["", "a.b_c/d:e@f+g-h", &a128],
                &["空格", "x y", &a129],
            ),
            (
                Field::Effort,
                &["", "future_3-new", &e32],
                &["x/high", "高", &e33],
            ),
            (
                Field::ExtraArgs,
                &["", "--model other 'two words'"],
                &["'", "--session-id=abc"],
            ),
            (
                Field::ExtraEnv,
                &["", "A=value", "A=x=y\n\n_2=有空格 \nEMPTY="],
                &[
                    "MISSING",
                    "=empty",
                    "1A=value",
                    "BAD-KEY=value",
                    "A=x\nA=y",
                    "A=x\0",
                    "A=x\ry",
                ],
            ),
            (
                Field::OptionAsAlt,
                &["true", "left", "right", "false"],
                &["", "both", "True"],
            ),
        ];
        for (field, valid, invalid) in cases {
            let mut fields = blank(AgentKind::Claude);
            for value in valid {
                assert!(apply(AgentKind::Claude, &mut fields, field, value).is_ok());
            }
            for value in invalid {
                assert_eq!(
                    apply(AgentKind::Claude, &mut fields, field, value)
                        .unwrap_err()
                        .field,
                    field
                );
            }
        }
        let mut fields = blank(AgentKind::Claude);
        apply(AgentKind::Claude, &mut fields, Field::Name, "  名称\t").unwrap();
        assert_eq!(fields.name, "名称");
        apply(
            AgentKind::Claude,
            &mut fields,
            Field::ExtraEnv,
            "B=x=y \nA=\n",
        )
        .unwrap();
        assert_eq!(env_text(&fields.launch).as_deref(), Some("A=\nB=x=y "));
        for key in [
            "ANYONE_SESSION_ID",
            "ANYONE_TAP_ACTIVE",
            "ANYONE_FUTURE",
            "TERM",
            "COLORTERM",
            "TERM_PROGRAM",
        ] {
            let error =
                parse_environment(AgentKind::Claude, &format!("{key}=fixture-secret")).unwrap_err();
            assert!(error.contains(key) && !error.contains("fixture-secret"));
        }
        assert_eq!(preview(AgentKind::Shell, &fields.launch), "$SHELL -l");
    }

    #[test]
    fn rejects_identity_overrides_and_keeps_ordinary_codex_option_values() {
        for &(kind, flags) in IDENTITY_FLAGS {
            for &flag in flags {
                for user_args in [flag.into(), format!("{flag}=fixture")] {
                    assert_eq!(
                        identity_argument(kind, &parse_args(&user_args).unwrap()),
                        Some(flag)
                    );
                }
            }
        }
        for &command in CODEX_SUBCOMMANDS {
            assert_eq!(
                identity_argument(
                    AgentKind::Codex,
                    &parse_args(&format!("-m model {command}")).unwrap()
                ),
                Some(command)
            );
        }
        for kind in [AgentKind::Claude, AgentKind::Agy, AgentKind::Pi] {
            assert_eq!(identity_argument(kind, &["--".into()]), Some("--"));
        }
        for (raw, flag) in [
            ("-conversation fixture", "--conversation"),
            ("-resume=fixture", "--resume"),
            ("--r fixture", "-r"),
            ("--c=true", "-c"),
        ] {
            assert_eq!(
                identity_argument(AgentKind::Agy, &parse_args(raw).unwrap()),
                Some(flag)
            );
        }
        for args in [
            "--model resume",
            "--config fork",
            "--model=resume",
            "-c 'x=1' --no-daemon",
            "--model=other",
            "-m other",
            "--image file.png resume",
            "--image file.png second.png resume",
            "-i file.png second.png resume",
            "-- -literal",
            "-- fork",
        ] {
            assert_eq!(
                identity_argument(AgentKind::Codex, &parse_args(args).unwrap()),
                None
            );
        }
        assert_eq!(
            identity_argument(AgentKind::Claude, &["-rid".into()]),
            Some("-r")
        );
        assert_eq!(
            identity_argument(AgentKind::Claude, &["-pr".into()]),
            Some("-r")
        );
        for (raw, command) in [
            ("'prompt first' fork", "fork"),
            ("--image=fixture.png resume", "resume"),
            ("-ifixture.png resume", "resume"),
            ("--image=file.png second.png --no-daemon resume", "resume"),
            ("--image file.png second.png --no-daemon resume", "resume"),
        ] {
            assert_eq!(
                identity_argument(AgentKind::Codex, &parse_args(raw).unwrap()),
                Some(command)
            );
        }
    }

    #[test]
    fn rejects_untracked_storage_remote_sessions_and_inline_credentials() {
        for &(kind, flags) in REMOTE_OPTIONS {
            for &flag in flags {
                let error = apply(
                    kind,
                    &mut blank(kind),
                    Field::ExtraArgs,
                    &format!("{flag}=fixture"),
                )
                .unwrap_err();
                assert!(error.reason.contains(flag) && error.reason.contains("远程会话"));
            }
        }
        for (kind, raw, hint) in [
            (AgentKind::Claude, "--background", "移出"),
            (AgentKind::Claude, "--bg", "移出"),
            (AgentKind::Agy, "-remote-agent", "远程会话"),
            (AgentKind::Pi, "--agent-dir /fixture", "PI_CODING_AGENT_DIR"),
            (AgentKind::Pi, "--session-dir=/fixture", "存放目录"),
            (AgentKind::Pi, "--api-key fixture-secret", "环境变量"),
            (AgentKind::Pi, "--api-key=fixture-secret", "环境变量"),
        ] {
            let error = apply(kind, &mut blank(kind), Field::ExtraArgs, raw).unwrap_err();
            assert!(error.reason.contains(hint) && !error.reason.contains("fixture-secret"));
        }
        let env = "PI_CODING_AGENT_SESSION_DIR=fixture-secret";
        let error = apply(
            AgentKind::Pi,
            &mut blank(AgentKind::Pi),
            Field::ExtraEnv,
            env,
        )
        .unwrap_err();
        assert!(error.reason.contains("存放目录") && !error.reason.contains("fixture-secret"));
        for (kind, key) in [
            (AgentKind::Pi, "PI_CODING_AGENT_DIR"),
            (AgentKind::Claude, "CLAUDE_CONFIG_DIR"),
            (AgentKind::Codex, "CODEX_HOME"),
        ] {
            assert!(
                apply(
                    kind,
                    &mut blank(kind),
                    Field::ExtraEnv,
                    &format!("{key}=/fixture")
                )
                .is_ok()
            );
        }
        for (kind, args) in [
            (AgentKind::Claude, "--remote-control --model sonnet"),
            (AgentKind::Agy, "--remote-control --project local"),
            (AgentKind::Codex, "--sandbox read-only"),
            (AgentKind::Codex, "-- --remote"),
            (AgentKind::Pi, "--provider openai --no-tools"),
        ] {
            assert!(apply(kind, &mut blank(kind), Field::ExtraArgs, args).is_ok());
        }
    }
}
