/// Read-only language-server operations available over RPC.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LspAction {
    #[default]
    Status,
    Definition,
    References,
    Hover,
    Implementation,
    TypeDefinition,
    DocumentSymbols,
    WorkspaceSymbols,
    Diagnostics,
    Completion,
    SignatureHelp,
}

impl LspAction {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Definition => "definition",
            Self::References => "references",
            Self::Hover => "hover",
            Self::Implementation => "implementation",
            Self::TypeDefinition => "type_definition",
            Self::DocumentSymbols => "document_symbols",
            Self::WorkspaceSymbols => "workspace_symbols",
            Self::Diagnostics => "diagnostics",
            Self::Completion => "completion",
            Self::SignatureHelp => "signature_help",
        }
    }
}

/// An LSP query against the active session's workspace. Positions are one-based.
#[derive(Debug, Clone, Copy, Default)]
pub struct LspQuery<'a> {
    pub action: LspAction,
    pub path: Option<&'a str>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub query: Option<&'a str>,
}

/// The existing LSP tool's human-readable output (JSON text for status).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspReply {
    pub text: String,
}

impl crate::Client {
    /// Query an existing language-server session without starting a server or invoking a model.
    pub fn lsp(
        &mut self,
        query: LspQuery<'_>,
        timeout: std::time::Duration,
    ) -> Result<LspReply, crate::ClientError> {
        let reply = self.call(
            "lsp",
            serde_json::json!({"action":query.action.as_str(), "path":query.path,
            "line":query.line, "column":query.column, "query":query.query}),
            timeout,
        )?;
        let text = reply["text"]
            .as_str()
            .ok_or(crate::ClientError::InvalidReply("lsp"))?;
        Ok(LspReply {
            text: text.to_owned(),
        })
    }
}
