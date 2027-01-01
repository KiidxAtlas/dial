//! `[verification]`: configured checks, requirement contracts, runners and independent review.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerificationConfig {
    /// Rerun explicitly model-registered helpers after settled mutation batches.
    pub auto_registered_checks: bool,
    /// Record check results the model runs and gate `finish` on failed checks that were never repaired.
    pub enabled: bool,
    /// Also run focused checks on the harness's own initiative: a behavioral baseline before edits,
    /// checks at `finish` and after the turn, and up to `repair_attempts` automatic repair rounds.
    /// Off leaves verification to the model, which the system prompt requires before yielding.
    pub automatic_checks: bool,
    pub repair_attempts: u8,
    pub commands: Vec<VerificationCommand>,
    /// Names of configured commands that check behavioral correctness, not only syntax or buildability.
    /// Explicit operator declaration; only failing-before/passing-after runs qualify as repair evidence.
    pub behavioral_checks: Vec<String>,
    /// Operator-owned Python argv override; empty selects the owning project's runner.
    pub python_command: Vec<String>,
    /// Optional operator-declared requirement -> evidence contract. Check names refer to commands.
    pub requirements: BTreeMap<String, VerificationRequirement>,
    /// Refuse completion while operator-declared requirement evidence is missing or stale.
    pub strict_requirements: bool,
    /// When the latest user request begins with a run verb and names an existing workspace path,
    /// refuse completion until a run naming that path was observed to stay up or exit zero.
    pub target_evidence: bool,
    /// Hold a completion that lacks a passing check on the final state (unattended effects, a
    /// validation command that could not launch, a new standalone output). Off by default.
    /// Failing checks still block while `enabled` is on.
    pub completion_evidence: bool,
    /// Optional runner identity for configured checks; never an installation or execution grant.
    pub runners: BTreeMap<String, VerificationRunner>,
    /// Operator assertion, keyed by configured check name, that a deterministic, side-effect-free
    /// check's entire workspace inputs are declared; enables dependency-aware reuse of its result.
    pub inputs: BTreeMap<String, VerificationInputs>,
    /// Bounded completion reconciliation for substantial/sensitive changes or artifact work with
    /// weak declared coverage; uses a permitted coach or one in-context self-review by default.
    pub review: IndependentReviewConfig,
    /// Once per instruction that changed the workspace, ask the agent to review the quality of its
    /// finished work (rendered visuals and code) before delivering its answer.
    pub quality_review: bool,
    /// In unattended runs, ask the session's model once, in a fresh context without tools, whether
    /// a result computed from named record files misread its input. Independent of `review`.
    pub result_review: bool,
}

impl Default for VerificationConfig {
    fn default() -> Self {
        Self {
            auto_registered_checks: false,
            enabled: true,
            automatic_checks: false,
            repair_attempts: 0,
            commands: Vec::new(),
            behavioral_checks: Vec::new(),
            python_command: Vec::new(),
            requirements: BTreeMap::new(),
            strict_requirements: false,
            target_evidence: true,
            completion_evidence: false,
            runners: BTreeMap::new(),
            inputs: BTreeMap::new(),
            review: IndependentReviewConfig::default(),
            quality_review: false,
            result_review: false,
        }
    }
}

/// The selected executable/module, not arbitrary programs imported by application code.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerificationRunner {
    pub program: String,
    pub module: Option<String>,
}

/// Declared workspace inputs of one check. Directories include their members recursively.
/// External tools and toolchains must stay stable; unknown shell or extension effects block reuse.
#[derive(Debug, Clone, Default, Serialize, Deserialize, Eq, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct VerificationInputs {
    /// Workspace-relative files or directories the check reads.
    pub paths: Vec<String>,
    /// Environment variable names whose values the check reads.
    pub environment: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IndependentReviewConfig {
    /// `None` (the default) uses a privacy-permitted `coach`, or one in-context self-review.
    /// `Some` is an explicit operator choice about independent coach review either way.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub min_changed_files: usize,
    /// Workspace-relative file or directory prefixes, in addition to count/evidence selection.
    pub sensitive_paths: Vec<String>,
    pub max_rounds: u8,
}

impl Default for IndependentReviewConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            min_changed_files: 4,
            sensitive_paths: Vec::new(),
            max_rounds: 1,
        }
    }
}

/// Evidence needed for a declared behavior. Passing checks show coverage, not independent proof.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VerificationRequirement {
    pub checks: Vec<String>,
    /// Require delivered native rendered pixels for the latest effect revision.
    pub visual: bool,
    /// Optional exact native capture target; never inferred from model claims.
    pub visual_target: Option<String>,
    /// Deliverable IDs whose claimed satisfaction must meet this operator-owned contract.
    /// Empty preserves the legacy requirement-only mapping.
    pub deliverables: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerificationCommand {
    pub name: String,
    pub command: String,
    /// File extensions without a dot that trigger this command; empty means any source edit.
    #[serde(default)]
    pub file_extensions: Vec<String>,
    #[serde(default = "default_verification_timeout")]
    pub timeout_secs: u64,
}

impl VerificationCommand {
    /// A project check as `/checks add` and `add_check` build it: the name is one word that does
    /// not start with `--` (the option prefix `/checks` reads), the command is not blank, and
    /// extensions drop a leading dot and blank entries.
    pub fn new(
        name: &str,
        command: &str,
        file_extensions: Vec<String>,
        timeout_secs: u64,
    ) -> anyhow::Result<Self> {
        if name.is_empty() || name.starts_with("--") || name.chars().any(char::is_whitespace) {
            anyhow::bail!("check name must be one word that does not start with --");
        }
        let command = command.trim();
        if command.is_empty() {
            anyhow::bail!("check command must not be empty");
        }
        Ok(Self {
            name: name.to_owned(),
            command: command.to_owned(),
            file_extensions: file_extensions
                .into_iter()
                .map(|ext| ext.trim().trim_start_matches('.').to_owned())
                .filter(|ext| !ext.is_empty())
                .collect(),
            timeout_secs,
        })
    }
}

fn default_verification_timeout() -> u64 {
    0
}
