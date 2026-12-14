//! The same failure identity and metadata for REST polling and authenticated webhooks.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{JOB_FAILURE, Job, Run, checked_repo, qualified_repo, repo_ref, text_field};
use crate::tools::exec::background::plain_terminal;

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubJobFailureKey {
    /// Lowercase host/owner/repo, including the instance even for public GitHub.
    pub repo: String,
    pub head_sha: String,
    pub run_id: u64,
    pub run_attempt: Option<u64>,
    pub job_id: u64,
}

impl GithubJobFailureKey {
    /// GitHub assigns a fresh job ID for each rerun. Some webhook payloads omit the
    /// attempt, so it is metadata rather than part of the cross-source deduplication key.
    pub fn dedupe_key(&self) -> Self {
        Self {
            run_attempt: None,
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubJobFailureStep {
    pub name: Option<String>,
    pub number: Option<u64>,
    pub conclusion: String,
}

impl GithubJobFailureStep {
    pub(super) fn from_json(value: &Value) -> Option<Self> {
        if value["status"] != "completed" || value["conclusion"] != "failure" {
            return None;
        }
        let name = text_field(value, "name");
        let number = value["number"].as_u64();
        (name.is_some() || number.is_some()).then(|| Self {
            name,
            number,
            conclusion: "failure".into(),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubJobFailure {
    pub key: GithubJobFailureKey,
    pub job_name: String,
    pub workflow_name: Option<String>,
    pub conclusion: String,
    pub failed_step: Option<GithubJobFailureStep>,
}

impl GithubJobFailure {
    /// Parse the job object of an already authenticated `workflow_job` webhook.
    /// The caller supplies the explicit, verified repository and instance.
    pub fn from_workflow_job(repo: &str, value: &Value) -> Option<Self> {
        checked_repo(repo).ok()?;
        let parsed = repo_ref(repo);
        parsed.host?;
        let head = value["head_sha"].as_str()?;
        if head.len() != 40 || !head.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let job = super::job_from_json(value)?;
        Self::from_job(
            repo,
            head,
            value["run_id"].as_u64().filter(|id| *id > 0)?,
            job.run_attempt,
            text_field(value, "workflow_name"),
            &job,
        )
    }

    pub(super) fn from_poll(repo: &str, run: &Run, job: &Job) -> Option<Self> {
        // The run snapshot supplies head and attempt when omitted by the jobs API.
        Self::from_job(
            repo,
            run.head_sha.as_deref()?,
            run.id,
            job.run_attempt.or(run.attempt),
            run.workflow_name.clone(),
            job,
        )
    }

    fn from_job(
        repo: &str,
        head: &str,
        run_id: u64,
        run_attempt: Option<u64>,
        workflow_name: Option<String>,
        job: &Job,
    ) -> Option<Self> {
        let conclusion = job.conclusion.as_deref()?;
        if job.id == 0
            || job.status.as_deref() != Some("completed")
            || conclusion == "cancelled"
            || !JOB_FAILURE.contains(&conclusion)
        {
            return None;
        }
        Some(Self {
            key: GithubJobFailureKey {
                repo: qualified_repo(repo),
                head_sha: head.to_ascii_lowercase(),
                run_id,
                run_attempt: run_attempt.filter(|attempt| *attempt > 0),
                job_id: job.id,
            },
            job_name: job.name.clone(),
            workflow_name,
            conclusion: conclusion.into(),
            failed_step: job.failed_step.clone(),
        })
    }

    pub fn job_url(&self) -> String {
        let key = &self.key;
        format!(
            "https://{}/actions/runs/{}/job/{}",
            key.repo, key.run_id, key.job_id
        )
    }

    pub fn render(&self) -> String {
        let field = |value: &str| plain_terminal(value).chars().take(200).collect::<String>();
        let key = &self.key;
        let mut text = format!(
            "GitHub Actions job {} [{}] in {} (run {}, job {}).\n{}",
            field(&self.job_name),
            field(&self.conclusion),
            field(self.workflow_name.as_deref().unwrap_or("unknown workflow")),
            key.run_id,
            key.job_id,
            self.job_url(),
        );
        text.push_str(&format!("\nCommit: {}", key.head_sha));
        if let Some(attempt) = key.run_attempt {
            text.push_str(&format!("; run attempt: {attempt}"));
        }
        if let Some(step) = &self.failed_step {
            text.push_str("\nFailed step: ");
            match (&step.name, step.number) {
                (Some(name), Some(number)) => text.push_str(&format!("#{number} {}", field(name))),
                (Some(name), None) => text.push_str(&field(name)),
                (None, Some(number)) => text.push_str(&format!("#{number}")),
                (None, None) => text.push_str("unknown"),
            }
        }
        text
    }
}
