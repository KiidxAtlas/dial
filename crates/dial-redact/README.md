# dial-redact

Find and redact credentials in text before it leaves the machine: logs, exported transcripts, prompts
sent to a model, bug reports.

Only anchored shapes count, so ordinary identifiers such as `token_expiry_seconds` survive:

- vendor tokens: GitHub, GitLab, OpenAI, Anthropic, AWS access keys, Google API keys, Slack, npm, Stripe
  (keys and webhook secrets), Hugging Face, SendGrid, JWTs;
- PEM private key blocks;
- `Bearer` tokens (the introducer stays) and the password in `scheme://user:password@host`;
- the literal values of secret-named environment variables (`*KEY*`, `*TOKEN*`, `*SECRET*`, `*PASSWORD*`,
  `*PASSWD*`, `*CREDENTIAL*`, `*AUTH*`).

There are no generic keyword or entropy rules. Each match becomes `[REDACTED:<name>]`.

```rust
// Patterns plus this process's secret-named environment values:
let clean = dial_redact::redact_text("Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345");
assert_eq!(clean, "Authorization: Bearer [REDACTED:BearerToken]");

// Patterns plus secrets you supply:
let secrets = dial_redact::env_secrets([("DB_PASSWORD".to_owned(), "correct-horse-battery".to_owned())]);
let (clean, count) = dial_redact::redact_with_secrets("pw=correct-horse-battery", &secrets);
assert_eq!((clean.as_ref(), count), ("pw=[REDACTED:EnvSecret]", 1));

// Every string in a JSON document (keys are left alone):
let key = format!("sk_live_{}", "abcdefghijklmnopqrstuvwx");
let mut doc = serde_json::json!({"log": [key]});
assert_eq!(dial_redact::redact_value(&mut doc), 1);
```

`patterns()` exposes the shapes and their byte spans for callers that mask or score instead of replacing.

Extracted from [Dial](https://github.com/KiidxAtlas/dial), which uses it for exports, shared sessions and
provider-bound masking. MIT licensed.
