//! Public selectors that exactly describe existing backend tool scopes.
//!
//! Whole-owner aliases resolve at selection time. Scoped selectors stay qualified until the
//! engine projects and admits the matching action. Never compile a scoped selector into a
//! whole-owner authorization.

/// Public function names are reserved independently of current profile and offer. Checked
/// against the execution route registry in dial-agent's grouped surface tests.
pub const PUBLIC_FAMILIES: &[&str] = &[
    "agent",
    "code_intel",
    "debugger",
    "edit",
    "git",
    "image_generate",
    "jobs",
    "mcp",
    "memory",
    "plan",
    "read",
    "search",
    "shell",
    "speech",
    "tools",
];

pub fn public_name_collision(name: &str) -> Option<String> {
    PUBLIC_FAMILIES.contains(&name).then(|| format!("tool name {name:?} is reserved by Dial's grouped public tools; rename the extension or operator tool and update its callers/configuration"))
}

pub const SEARCH_PATHS: (&str, &str, &str) = ("search", "paths", "glob");
pub const SEARCH_IMAGE: (&str, &str, &str) = ("search", "image", "image_search");
pub const PLAN_FINISH: (&str, &str, &str) = ("plan", "finish", "finish");
pub const EDIT_STRUCTURAL: (&str, &str, &str) = ("edit", "structural", "ast_edit");
pub const EDIT_REVERT: (&str, &str, &str) = ("edit", "revert", "revert_edit");
pub const SHELL_RUN: (&str, &str, &str) = ("shell", "run", "bash");
pub const CODE_INTEL_LANGUAGE_SERVER: (&str, &str, &str) = ("code_intel", "language_server", "lsp");
pub const IMAGE_GENERATE: (&str, &str, &str) = ("image_generate", "generate", "image_gen");
pub const SPEECH_SPEAK: (&str, &str, &str) = ("speech", "speak", "tts");
pub const TOOLS_REPORT_ISSUE: (&str, &str, &str) = ("tools", "report_issue", "report_tool_issue");

#[derive(Clone, Copy)]
pub struct ScopedAction {
    pub selector: &'static str,
    pub public: &'static str,
    pub action: &'static str,
    pub owner: &'static str,
    pub argument: ScopedArgument,
}

#[derive(Clone, Copy)]
pub enum ScopedArgument {
    Tag(&'static str, &'static str),
    Ast(bool),
}

impl ScopedArgument {
    pub const fn tag(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Tag(field, value) => Some((field, value)),
            Self::Ast(_) => None,
        }
    }

    pub fn matches(self, arguments: &serde_json::Value) -> bool {
        if !arguments.is_object() {
            return false;
        }
        match self {
            Self::Tag(field, value) => {
                arguments.get(field).and_then(serde_json::Value::as_str) == Some(value)
            }
            Self::Ast(expected) => match arguments.get("ast") {
                None => !expected,
                Some(value) => value.as_bool() == Some(expected),
            },
        }
    }
}

pub const PLAN_VIEW: ScopedAction = ScopedAction {
    selector: "plan.view",
    public: "plan",
    action: "view",
    owner: "todo",
    argument: ScopedArgument::Tag("op", "view"),
};
pub const PLAN_CREATE: ScopedAction = ScopedAction {
    selector: "plan.create",
    public: "plan",
    action: "create",
    owner: "todo",
    argument: ScopedArgument::Tag("op", "set"),
};
pub const SEARCH_TEXT: ScopedAction = ScopedAction {
    selector: "search.text",
    public: "search",
    action: "text",
    owner: "grep",
    argument: ScopedArgument::Ast(false),
};
pub const SEARCH_STRUCTURE: ScopedAction = ScopedAction {
    selector: "search.structure",
    public: "search",
    action: "structure",
    owner: "grep",
    argument: ScopedArgument::Ast(true),
};
const SCOPED: &[ScopedAction] = &[PLAN_VIEW, PLAN_CREATE, SEARCH_TEXT, SEARCH_STRUCTURE];

pub fn scoped(name: &str) -> Option<ScopedAction> {
    SCOPED
        .iter()
        .copied()
        .find(|scope| name.eq_ignore_ascii_case(scope.selector))
}

pub fn scoped_names() -> impl Iterator<Item = &'static str> {
    SCOPED.iter().map(|scope| scope.selector)
}

/// For inventory/schema lookup only. Never use this result as an execution allowlist.
pub fn schema_owner(selection: &str) -> &str {
    scoped(selection).map_or(selection, |scope| scope.owner)
}

const WHOLE_OWNER_ACTIONS: &[(&str, &str, &str)] = &[
    SEARCH_PATHS,
    SEARCH_IMAGE,
    PLAN_FINISH,
    EDIT_STRUCTURAL,
    EDIT_REVERT,
    SHELL_RUN,
    CODE_INTEL_LANGUAGE_SERVER,
    IMAGE_GENERATE,
    SPEECH_SPEAK,
    TOOLS_REPORT_ISSUE,
];

/// Resolve explicit `family.action` and `family.*` spellings to equivalent native owners.
/// A bare name is always a legacy owner/provider identifier, never a wildcard.
pub fn equivalent_owner(selector: &str) -> Option<&'static str> {
    let (family, action) = selector.split_once('.')?;
    if family.eq_ignore_ascii_case(SHELL_RUN.0) && action == "*" {
        // The shell family is exactly the bash contract; process job/watch controls are separate.
        return Some(SHELL_RUN.2);
    }
    WHOLE_OWNER_ACTIONS.iter().find_map(|&(group, op, owner)| {
        (family.eq_ignore_ascii_case(group) && action.eq_ignore_ascii_case(op)).then_some(owner)
    })
}

/// Keeps existing names (including their case) untouched. This runs only at operator selection
/// boundaries, never for stored call identities, policy rules, or learned harness validation.
pub(in crate::config) fn resolve_operator_allowlist(names: &mut [String]) {
    for name in names {
        if let Some(owner) = equivalent_owner(name) {
            *name = owner.to_owned();
        } else if let Some(scope) = scoped(name) {
            *name = scope.selector.to_owned();
        }
    }
}

/// A qualified selector is a reserved user-facing selection syntax, not a provider prefix.
pub fn is_qualified(selector: &str) -> bool {
    selector.split_once('.').is_some_and(|(family, action)| {
        !family.is_empty()
            && family.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_')
            && (action == "*"
                || (!action.is_empty()
                    && action
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_')))
    })
}

pub const UNSUPPORTED: &str = "not supported as an exact backend allowlist selection";
