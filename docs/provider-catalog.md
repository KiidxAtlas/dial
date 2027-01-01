# Provider and model catalog

In Desktop, **Settings → Models & providers → Connected providers** lists signed-in accounts and saved catalog API keys. **Manage** opens that provider's controls without changing credentials. Use **Test connection** in an open project to check access. **Add a provider** is one searchable list; each entry offers sign-in, an API key or both. **Other ways to connect** covers a local server (Ollama or LM Studio), custom endpoint or CLI. Saved custom endpoints are listed in their own section.

Dial bundles the provider registry and model pricing/capability cards in `crates/dial-llm/src/llm/auth_state/catalog/` (`providers.json` and `models.json`). Each file's `source` header identifies the bundle. Third-party attribution for the catalog data is in `THIRD_PARTY_NOTICES` at the repository root.

`catalog::provider_endpoint` resolves known provider IDs to base URL, credential environment variable, and wire protocol. Selecting a bundled provider (for example `together` or `fireworks`) therefore needs only its own API key in the environment, without a local `[providers.*]` endpoint stanza. Credentials remain bound to the provider's configured origin; Dial does not forward a provider key to a different host.

The bundled model catalog exposes `known_context_window` and `model_capabilities` for inference budgeting and thinking configuration. Runtime discovery/provider metadata takes precedence over the bundled card. List prices are estimates, not invoices; missing usage or unpriced cards remain unknown. A provider-reported cost takes precedence over calculated list pricing where available, and subscriptions are not reported as API invoices.

A Claude model released after the build you run does not need a `models.json` edit to get thinking
and effort controls. Dial saves supported thinking types and effort levels from Anthropic
discovery for the exact route. A nonempty reported level list supersedes catalog levels;
an incompatible mode never inherits the card's default effort or wire names. Explicit
profiles still lead. The model list uses the same limit and media resolver as request
preparation. An internal fallback budget is not advertised as a known model limit.

## Updating model cards without replacing Dial

An operator can distribute **signed local snapshots** independently of the application.
Set `DIAL_MODEL_CARDS` to an absolute regular file path and `DIAL_MODEL_CARDS_PUBLIC_KEY`
to standard base64 of a dedicated, trusted 32-byte raw Ed25519 public key in the engine's
launch environment. Pin the key separately, not from the update itself. Restart the engine
after replacing the file. Provider refresh only refreshes live listings, not this snapshot.
No network fetch or default signing authority is configured.

The file is the 64-byte detached Ed25519 signature followed by the exact UTF-8 JSON bytes
it signs (4 MiB total maximum). Example payload, with `expires` in Unix seconds:

```json
{"schema":"dial-model-cards-v1","expires":1893456000,"models":{"openai":[{"id":"example-new-model","c":128000,"o":8192,"r":1,"t":"effort","e":["low","high"],"f":["no-sampling"]}]}}
```

To publish locally with OpenSSL 3 and an existing dedicated signing key outside the
workspace, write the payload to `cards.json` and run in a private staging directory:

```sh
openssl pkeyutl -sign -rawin -inkey "$SIGNING_KEY_PATH" -in cards.json -out cards.sig &&
cat cards.sig cards.json > cards.signed
```

Distribute only `cards.signed`. Use short expirations: expiration is checked on first
catalog use in each process; an older still-valid snapshot can be replayed. Each row is
a **complete replacement** or addition by exact ID under an existing catalog provider,
using `models.json` fields except `w`. Keep any required sampling facts and prices when
replacing a row. Cards cannot configure endpoints, credentials, headers or protocols.
The bundled catalog remains available if verification, expiry or validation fails;
discovery reports the rejection. Unset `DIAL_MODEL_CARDS` and restart to revert.

## Model purpose and selection

`/models` separates **chat**, **embedding**, **image**, and **other** models using structured provider
metadata and exact catalog records, not words in a model's name or status. Unknown types remain
visible and chat-selectable for compatibility with custom endpoints; their details say **kind unknown**.
The CLI shows a **KIND** column; `dial models --kind embedding` filters by an exact declared type,
and `dial models --json` includes `metadata.kind`.

Enter on a chat model selects the main model. Enter on an embedding model assigns **embedding**,
not main; `/roles` and Ctrl+A expose compatible assignments. Model cycling and scoped chat-model
lists exclude known non-chat models. Enter on an image-generation model assigns the **image** role,
which follows the main model when unassigned. The **Images** group lists image generators; **Get models**
has an image-model shelf. Reranking and audio-only models remain under **other** and do not have a
general-purpose Dial role. Vision-capable chat models remain chat models. The request layer rejects
known non-chat types before making a chat request, including selections loaded from configuration.

LM Studio embeddings can be assigned to the embedding role without being marked unavailable merely
because they cannot chat. Downloaded embedding checkpoints are shown separately; Dial's supervised
MLX chat server does not serve them. Run an embedding-capable server and configure its endpoint.
See [embedding configuration](model-embeddings.md) and [local downloads](model-downloads.md).

Use `/providers` for endpoint, protocol and credential configuration, `/model settings` for
per-model controls, and [model routing](model-routing.md) for role assignments. Capability metadata
can be incomplete: an unknown capability is not proof of support. Operator profiles override reported
vision/tool support, context/output limits and supported request options; they do not install a new
runtime or turn an embedding checkpoint into a chat model.

The vision, tools and reasoning badges in `/models` come from structured metadata, never model names:
live provider fields first (Anthropic `capabilities`, Gemini `thinking`, OpenRouter modalities and
supported parameters, Ollama `/api/show`, LM Studio `type`/`capabilities`, local checkpoint configs and
chat templates), then the exact bundled catalog record. That is the same order the request layer uses.
`?` means no source declared the capability. A model that declares no tool calls is flagged: Dial refuses
requests that offer it tools, so either pick a tool-capable model or set `capabilities.tools = false` in
`/model settings` to use it for chat only. Images sent to a model without vision become text notes.

### Image generation

The **Images** group uses explicit image-output metadata, exact documented model IDs on direct
provider endpoints, or a model profile's `capabilities.image_generation`. OpenAI/xAI image-only
models are not chat models; Gemini image-capable chat models can serve both roles. MLX-Serve must
advertise its native image capability. Vision alone never enables generation, and an explicit
`disabled` capability vetoes image use.

Native Gemini, explicit Vertex/Imagen, BFL, ComfyUI workflows, fal and Replicate use distinct
transports rather than an assumed OpenAI image endpoint. Services without a compatible model-list
API use explicitly configured profiles or `[image]` settings; Dial does not guess installed workflows
or enumerate access by attempting billed generations. See [image providers](image-generation.md)
for endpoints, credential variables, model inputs, workflows and cancellation limits.

## Independent authentication methods

In `/providers`, select a provider and choose **Use API key** or **Use sign-in or subscription**
where both routes are supported. The choice is saved as `providers.<id>.auth` and applies to that
provider's main and role backends. Switching methods keeps both credentials; signing in, signing
out, replacing a key, and removing a key do not change an explicitly selected method.
Changes apply between turns through the existing settings reload, without restarting Dial.

```toml
[providers.anthropic]
base_url = "https://api.anthropic.com/v1"
auth = "api-key" # or "oauth" for Claude subscription sign-in
```

`api-key` uses only the API-key resolver (`--api-key`, environment, then saved URL-scoped key),
without reading or refreshing sign-in credentials. `oauth` uses only the provider's sign-in flow;
missing, unreadable, expired or rejected sign-in credentials never fall back to API-key billing.
Quota exhaustion does not automatically switch methods. API-key selection does not make an
OAuth-only provider endpoint accept API keys; the endpoint must support the chosen route.
OpenAI API-key usage remains `openai`, and ChatGPT subscription usage remains `chatgpt`. The
`openai` provider speaks the Responses API (`/v1/responses`), so reasoning models keep their
encrypted reasoning between tool calls and Responses-only models (`-codex`, `-pro`) are reachable.
An explicit `protocol = "chat-completions"` on the endpoint still selects chat completions.
OpenRouter browser sign-in creates an API key rather than a second subscription credential.

For compatibility, omitted `auth` (or `auth = "auto"`) preserves legacy credential selection:
canonical Anthropic prefers a stored subscription, and generic OAuth providers prefer a stored
grant. Choose a method explicitly to stop sign-in state from affecting routing. Saving a key
alone does not change this legacy choice. **Remove API key** removes only the saved key;
subscription/OAuth sign-out removes only that sign-in. Environment keys remain independently set.

### Reset a provider

In `/providers`, **X** or **Delete**, then **Enter** to confirm, resets the selected
provider to **not set up**, including built-in local servers such as Docker Model Runner
and MLX-Serve. The selected scope retains an empty disabled provider record so discovery
cannot reconnect it from a running server, an environment key, or an old model selection.
A Global reset also clears this project's override; a Project reset masks the inherited
Global connection without deleting its definition.

Reset also removes Dial's saved URL-scoped API keys for the connection and its provider
sign-ins; these credentials are shared across projects (and a URL-scoped key may be used
by another provider at that URL). Pending sign-in for that provider is cancelled. A failure
to clear credentials is reported, not presented as a successful complete reset. Resetting
ChatGPT forgets local account registrations, tokens and cached model lists; it does not claim remote revocation.
Environment variables, external server processes, installed software, downloaded weights,
and session history are not deleted. The provider remains available for **Set up provider**.
For a custom endpoint with no setup URL, use **Edit configuration / endpoint** to enter one.

### Anthropic subscription sign-in

Open `/providers`, select **Anthropic**, choose **Sign in with Claude subscription**, and complete
authorization in your browser. Select **Use sign-in or subscription** to pin that route, or
**Use API key** to keep the subscription signed in while using API billing.

In Desktop, with an Anthropic model active, open the composer’s model picker, expand **Current**, choose **Claude
Subscription** or **Anthropic API Key** under **Billing**, then **Save**. The label shows whether
this changes Anthropic for this project or all projects, including role models. **Auto** prefers
subscription sign-in when available. The selector is for the official endpoint only.

For Claude or ChatGPT, if no browser opens, close the providers panel and use the sign-in
URL in the terminal notice. The browser must be able to reach Dial's localhost callback. If the
callback port 54545 is already in use, Dial asks you to paste the redirect URL from the browser's
address bar (or the authorization code) instead.
RPC clients receive the same URL in `auth_url` while the login is pending.
Dial stores access and refresh tokens in its private user directory, refreshes access before
requests, fingerprints harness requests with Claude Code's billing-header and body attestation,
and sends subscription requests only to Anthropic's official API endpoint and protocol.
Custom Anthropic endpoints use their own API keys; subscription tokens are not sent to them.
Saving a model on the built-in Anthropic route reuses that route's listing in `/providers` and
`/models`; a different endpoint or an explicit credential override remains separate.
Discovery follows the selected authentication method. Unreadable subscription storage can be
repaired by signing in again, or bypassed by explicitly selecting API key. Sign-out itself requires
readable state; it does not discard corrupt files. Providers with zero discovered models remain
in `/providers` so they can be configured.

**Account-policy warning:** this route identifies itself using Claude Code client metadata and
billing attestation. It is not an official Dial integration and may violate provider terms, put
your account at risk, or stop working when upstream changes. Dial warns when using this backend;
the existing sign-in flow remains available without an additional opt-in. Select API-key
authentication if you do not accept that risk. A successful local test does not establish
provider permission or live compatibility.

## Providers and discovery

The catalog finds cached Hugging Face snapshots and models downloaded by LM Studio (its
`downloadsFolder`, default `~/.lmstudio/models`), listed under **Local models**: MLX checkpoints
are served by dial's own MLX server (so LoRA training applies), and running LM Studio, Ollama and llama.cpp
servers on their usual loopback ports, plus Docker Model Runner (`docker-model-runner`, `http://127.0.0.1:12434/engines/v1`, override with `DOCKER_MODEL_RUNNER_BASE_URL`; see [docker.md](docker.md)) and Osaurus (`osaurus`, `http://127.0.0.1:1337/v1`, override with `OSAURUS_BASE_URL`). It also discovers OpenAI-compatible endpoints and Anthropic's
Messages API. OpenAI, Anthropic, Google Gemini, OpenRouter, Groq, Mistral and DeepSeek have setup presets.

Interactive refreshes keep one active discovery scan and coalesce pending refreshes to the latest
configuration. Superseded scans cannot publish over newer requests. Gemini and Anthropic model
lists follow opaque continuation tokens on the original authenticated endpoint, within one shared
listing deadline (one second for local endpoints, five seconds remote), 16 pages, 512 raw model rows
and 2 MiB of response bytes. Repeated/invalid cursors or incomplete listings fail without replacing
the saved catalog with a partial first page.

Ollama `/api/show` capability enrichment is optional: at most 16 requests, eight concurrently, share
a one-second budget. Remaining models stay listed with unknown capabilities. Single-model metadata
and context-window lookups share an immutable parsed catalog snapshot instead of copying unrelated
rows; file-version invalidation is unchanged. These bounds and allocation changes are not measured
latency or live-provider compatibility results.

Dial can list complete embedding models in the local Ollama store (`OLLAMA_MODELS` or
`~/.ollama/models`) before the server is running. It reads manifest and model metadata only; it
doesn't start the server, pull weights, or use local files to populate a remote Ollama route.
Live model metadata takes precedence when present. An installed entry is selectable for the
embedding role but doesn't verify inference: using it still requires a reachable Ollama server
(or automatic Ollama startup). Standalone Hugging Face, MLX and GGUF downloads are not models
installed in Ollama.

**LM Studio**

Select the LM Studio provider/model as before. Native metadata now prefers
[`GET /api/v1/models`](https://lmstudio.ai/docs/developer/rest/list-models), with legacy v0
fallback only when the route is unsupported (404, 405 or 501). Authentication failures,
malformed replies and transport errors are not treated as old-server detection.
Declared vision/tool capabilities, model purpose and loaded-instance identifiers enrich the
catalog. Context checks use the selected instance's configured context, or the smallest known
loaded context when addressing a key with several instances; unknown capacity stays unknown.
Dial does not reload models or change memory/context allocation. Advertised reasoning options
are metadata, not an invented mapping to a different wire parameter. Inference retains the
OpenAI-compatible transport and Dial-owned tools/approvals; LM Studio's autonomous integrations
are not enabled.

OpenRouter routing and optional Gemini explicit caching are configured through exact-model
profiles; see [transport configuration](llm-transport.md#provider-specific-routing-and-explicit-caching).

**Osaurus**

Start Osaurus's server and select a model under the **Osaurus** provider in Models. Dial uses
`http://127.0.0.1:1337/v1` by default; `OSAURUS_BASE_URL` overrides discovery, and an explicit
provider configuration can supply an endpoint, API key and request headers as usual.

Osaurus's sparse OpenAI model list is enriched from its Ollama-compatible `/api/show`: declared
tool use, image input, reasoning, model purpose and trained context become catalog metadata.
Explicit listing values take precedence. Enrichment shares the same 16-request, eight-concurrent,
one-second budget as Ollama; missing, invalid or unavailable metadata does not hide models or
invent capabilities. These are server declarations, not guarantees of model quality; for example,
a model incorrectly advertised as chat by the server is not reclassified from its name.

Normal inference stays on `/v1/chat/completions`. Dial owns tool execution, approvals, history,
memory and cancellation; selecting Osaurus does not activate its autonomous `/agents/{id}/run`
endpoint or implicitly import its memory or MCP tools. No extra agent tool calls are added.
Vision metadata does not imply image generation.

Osaurus documents automatic content-addressed prefix caching. Dial preserves unchanged initial
instructions and tool schemas across otherwise unchanged turns, without speculative cache slots,
warm-up requests or a session/cache key. Cache reuse depends on the actual prompt prefix and server
version; it is not a promised speed advantage over LM Studio. See the
[upstream API guide](https://github.com/osaurus-ai/osaurus/blob/main/docs/OpenAI_API_GUIDE.md).

Optional live checks (the second loads the named model and performs inference):

```sh
DIAL_TEST_OSAURUS_MODEL="your-installed-model-id" cargo test --locked -p dial-llm --lib osaurus_live_discovery -- --ignored
DIAL_TEST_OSAURUS_MODEL="your-installed-model-id" cargo test --locked -p dial-llm --lib osaurus_live_streams -- --ignored
```

SambaNova (`SAMBANOVA_API_KEY`, `https://api.sambanova.ai/v1`) and Inception (`INCEPTION_API_KEY`, `https://api.inceptionlabs.ai/v1`) are OpenAI-compatible chat-completions providers with bundled model cards (SambaNova `gpt-oss-120b`; Inception `mercury-2`, `mercury-2.5`, `mercury-3`). Inception's `minimal` reasoning rung is sent on the wire as `instant` (declared per model by the catalog's `m` effort-wire map); `low`, `medium` and `high` send their own names.

**Hosted OpenAI-compatible providers and gateways.** These chat-completions providers need only their API key; models come from each provider's live `/models` list (no bundled model cards), and none is probed until its key is set:

| Provider id | Service | Key variable | Base URL |
|---|---|---|---|
| `chutes` | Chutes | `CHUTES_API_KEY` | `https://llm.chutes.ai/v1` |
| `featherless` | Featherless | `FEATHERLESS_API_KEY` | `https://api.featherless.ai/v1` |
| `friendli` | Friendli serverless | `FRIENDLI_TOKEN` | `https://api.friendli.ai/serverless/v1` |
| `hyperbolic` | Hyperbolic | `HYPERBOLIC_API_KEY` | `https://api.hyperbolic.ai/inference/v1` |
| `nebius` | Nebius Token Factory | `NEBIUS_API_KEY` | `https://api.tokenfactory.nebius.com/v1` |
| `ovhcloud` | OVHcloud AI Endpoints | `OVHCLOUD_API_KEY` | `https://oai.endpoints.kepler.ai.cloud.ovh.net/v1` |
| `portkey` | Portkey gateway | `PORTKEY_API_KEY` | `https://api.portkey.ai/v1` |
| `requesty` | Requesty router | `REQUESTY_API_KEY` | `https://router.requesty.ai/v1` |
| `scaleway` | Scaleway Generative APIs | `SCALEWAY_API_KEY` or `SCW_SECRET_KEY` | `https://api.scaleway.ai/v1` |
| `upstage` | Upstage | `UPSTAGE_API_KEY` | `https://api.upstage.ai/v1` |

Gateway model ids keep the gateway's own naming: Requesty uses `provider/model` (for example `openai/gpt-5`), and Portkey uses Model Catalog ids (`@provider-slug/model`). A self-hosted LiteLLM proxy is not bundled because its address is yours: configure it as an ordinary chat-completions endpoint (for example `base_url = "http://localhost:4000"` with its master key in `api_key_env`).

GitHub Models (`github-models`) is no longer offered: GitHub [retired the service on July 30, 2026](https://docs.github.com/en/github-models). A saved selection of the bare `github-models` id, or any endpoint on `models.github.ai`, fails with that reason instead of falling through to another route; choose another provider with `/model`. A custom endpoint you configured under that id at another address keeps working.

When a provider lists several key variables, Dial reads the first one that is set, in the order shown; with none set it reports the first. For example Command Code accepts `COMMAND_CODE_API_KEY`, `COMMANDCODE_API_KEY` or `CMD_API_KEY`, and Ollama Cloud (`ollama-cloud`, native Ollama API at `https://ollama.com`) accepts `OLLAMA_API_KEY` or the older `OLLAMA_CLOUD_API_KEY`.

**Perplexity.** `perplexity-agent` is Perplexity's Agent API (`PERPLEXITY_API_KEY`, `https://api.perplexity.ai/v1`), spoken over the Responses protocol. It serves third-party models under ids such as `openai/gpt-5.5` and supports custom function tools. The `search_results` items it returns alongside an answer are dropped: the cited answer is in the message text, and the items are neither executed nor replayed. The older Sonar chat-completions API at the bare host is not bundled because it has no function tools, which an agent needs.

**StepFun regions.** `stepfun` is the global platform (`https://api.stepfun.ai/v1`) and `stepfun-cn` is the China platform (`https://api.stepfun.com/v1`). Keys are issued per platform, so each row reads its own variable: `stepfun` reads `STEPFUN_API_KEY` and `stepfun-cn` reads `STEPFUN_CN_API_KEY`.

**OpenCode Zen and Go.** `opencode-zen` and `opencode-go` serve each model over the wire its upstream speaks. Claude models use Anthropic Messages, GPT models use Responses, Gemini models on Zen use the Gemini API, and the rest use chat completions. The bundled model cards record this per model, and Dial selects it automatically on the bundled endpoint. An explicit `protocol` or a custom base URL overrides it. Every request to `opencode.ai` carries a stable `x-opencode-session` header (the Dial session id) and a `dial/<version>` User-Agent, which OpenCode Go requires.

TypeSafe System One is a judgment-only backend, not a chat provider. Assign it to the `decision` role (`provider = "typesafe"`, `model = "jev-latest"` by default) and set `TYPESAFE_API_KEY`; `TYPESAFE_BASE_URL` overrides `https://api.typesafe.ai`. Live judgments including busy classification POST `{base}/v1/systemone` with a typed `choice` question. A missing key does not substitute another model. Automatic reasoning effort only reads matching cached answers unless [decision advice](model-routing.md#optional-live-decision-advice) is enabled.

**GitLab Duo Agent** (`gitlab-duo-agent`, protocol `gitlab-duo-agent`, `https://gitlab.com`) runs GitLab's Duo Agent Platform workflows over a WebSocket. Authenticate with `GITLAB_TOKEN` (personal access token with `api` scope) or the `gitlab-duo-agent` OAuth sign-in. Set `GITLAB_DUO_PROJECT` to a full project path (`group/subgroup/project`) to choose the project; when unset, Dial uses the first project where the user has Developer or higher access. Nested projects resolve their root group from the namespace's full path. Dial creates a workflow for the conversation and streams the agent's checkpoint text as it arrives. Server-side `runMCPTool` actions become ordinary Dial tool calls, so approvals, sandbox confinement and tool output apply unchanged; results return to the same workflow. Workflow approval statuses that carry a tool action surface as that tool call through the normal approval gate, and a denial is sent back as the tool result. An approval status with no tool action still fails the turn. Workflows are reused across turns of one session. Resetting, cancelling or forgetting a session sends a best-effort REST stop (5-second cap) before closing the socket. Step-limit and transient "Duo Agent Platform" errors restart the workflow with the transcript (at most four step-limit restarts and one transient retry); text already streamed in the turn is not repeated after a restart.

**Additional local servers.** Start KoboldCpp (default `http://127.0.0.1:5001/v1`) or Xinference (`http://127.0.0.1:9997/v1`) and load a chat model, then refresh Dial’s model list. Dial discovers their OpenAI-compatible model lists and routes selections as `koboldcpp/<model>` or `xinference/<model>`. Override the base URLs with `KOBOLDCPP_BASE_URL` or `XINFERENCE_BASE_URL`. Dial does not install or update these servers; manage them with their original installer.

#### Browse inference engines

In Desktop, open **Settings → Models & providers → Local models → More → Inference engines**. Search by name or format (for example, `GGUF`). Choose **Download** or **Build** and review the setup prompt. Installing an engine does not download a model or switch your conversation. To select the engine for a compatible local model, open its settings (gear) in the model picker and use **Runs with**.

#### Muse Inference

**Download in Desktop:** Open **Settings → Models & providers → Local models → Chat models**, leave the format filter on **Any format**, search for `Glimmer` or `Muse Inference`, and click **Download**. Dial asks separately before installing the runtime (0.1.0rc5 with managed Python 3.12) and pulling Glimmer 1.5 text weights (16–18 GB). Already-installed components are skipped. The pull changes the Muse CLI’s default model, not the current Dial conversation.

If an older Dial reports `Revision Not Found` for Glimmer 1.5, update Dial and retry **Download**. Dial supplies a corrected snapshot to Muse for this pull only. Existing complete exports remain usable without downloading them again.

Choose Glimmer in the on-device picker. Leave the engine on **Automatic** or select **Muse Inference** for this model. Dial starts the selected export on loopback when needed. Muse is not a loader for GGUF or MLX. Managed downloads support Apple silicon on macOS 26.2+ and Linux x86_64 with NVIDIA CUDA. You can point `DIAL_MUSE_INFERENCE` at an existing executable.

**External server:** For other platforms, including Windows clients or AMD Linux servers, use a supported host and follow [Meta’s installation instructions](https://github.com/meta-models/muse-inference#quickstart), including the ROCm steps for AMD.

For Glimmer 1.5, run these commands in the server environment:

```sh
muse-inference pull glimmer
muse-inference serve
```

Leave the external server running, refresh Dial’s model list and choose **Muse Inference** → `glimmer_1_5`. Dial checks `http://127.0.0.1:8000/v1/models` without an API key. Set `MUSE_INFERENCE_BASE_URL` in Dial’s environment to change the base URL (include `/v1`). Only served chat models with the documented IDs appear: `muse-inference/glimmer_1_5` (1.5) or `muse-inference/muse-glimmer-30B` (1.0). The download alias `glimmer` is not a model ID.

**Local model formats.** Dial detects the format from the files in the model directory. Both formats share the local route
(`provider = "mlx"` in configuration), but `/models` names GGUF entries `gguf/…` and its detail line names the serving
runtime. An Atomic-only GGUF names Atomic Engine instead of suggesting a llama.cpp installation;
it is unavailable locally outside Apple Silicon macOS. Other GGUF entries note when `llama-server` is missing.
- **MLX** (`config.json` + safetensors): served by `mlx_lm`/`mlx_vlm`; supports LoRA, steering and runtime tuning.
  Inkling-2-Mini (`model_type: inkling2_loop`) uses MLX-LM for both text and image input. If upgrading an existing install, review `/setup update mlx-runtime` before selecting the model.
- **GGUF** (a `.gguf` file, or a directory holding one; sharded files load from the first shard): served by llama.cpp's `llama-server` (found via `DIAL_LLAMA_SERVER`, the executable saved with `/setup llama-cpp use <path>`, `PATH`, `/opt/homebrew/bin` or `/usr/local/bin`) with `--jinja` and one slot. Tool and reasoning support come from the chat template in the GGUF header; a sibling `mmproj*.gguf` is passed as `--mmproj` and marks the model as vision-capable. `--ctx-size` is the configured context window, or else the largest window the memory estimate below allows (never the full native window by default). Constrained repair uses llama.cpp's JSON-schema grammar, and sampling names are translated (`repeat_penalty`, `repeat_last_n`). `[local_runtime]` maps `draft_model` (a local GGUF) and `num_draft_tokens` to `--model-draft`/`--spec-draft-n-max`, and `kv_bits` 8 or 4 to a `q8_0`/`q4_0` KV cache; the MLX-only `kv_group_size` and `quantized_kv_start` are rejected. An adapter must be a GGUF LoRA (`--lora`); steering and LoRA training need MLX weights.
- **Splash** (`manifest.json` with `target/` and `tokenizer/`): only LM Studio can run these. Load the model in LM Studio and select it under the LM Studio provider; Dial's own launcher reports this instead of failing obscurely.

For supported Inkling-2-Mini GGUF files, Atomic uses the optional DSpark companion only when the fitted window is known and at most 4,096 tokens. Larger windows use the target model alone; installing the companion does not reduce the context available to Dial.

GGUF context fitting distinguishes unavailable memory information from an exhausted budget. With
known physical memory, a model that cannot fit the minimum 256-token context within the estimated
serving budget is refused before launch with a smaller-model/quantization hint; it never falls back
to allocating the full native window in that case. Unknown memory retains the native/requested fallback.

The improvement pipeline probes capabilities per format: MLX runs the full gradient and adapter reload probe. For GGUF, Dial checks the selected loader's compatibility and executable before reporting inference and evaluation available; it does not load weights in this probe or enable LoRA training. Terminal setup offers llama.cpp only for models routed to it. Splash is reported unsupported with the LM Studio hint.

**Local chat templates.** Dial combines leading system/developer instructions into one system
message for its supervised local servers. Later instructions and request-local guidance stay at
their original conversation boundary as user messages; tool calls, tool results and images keep
their order. This wire-only projection leaves saved history and remote-provider requests unchanged.
It supports templates such as Ornith's that reject system messages outside the first position.

**Train once, serve anywhere.** `dial improve fuse [VERSION] --out <dir>` merges a LoRA version (default: the active one) into its MLX base and writes a standalone MLX checkpoint at the base quantization. Dial, LM Studio and `mlx_lm` then serve the improved model without loading an adapter. `--dequantize` writes full-precision weights instead, the input llama.cpp's `convert_hf_to_gguf.py` expects when you want a GGUF build. Dial does not write GGUF itself: `mlx_lm`'s exporter produces files current llama.cpp cannot load for BPE tokenizers (Llama 3, Qwen, SmolLM and similar), and llama.cpp's converter needs PyTorch, which Dial's runtime does not install.

**Choosing a local model.** `dial models recommend` estimates which downloaded MLX checkpoints and GGUF files fit this machine (Splash bundles are not sized). It reads physical memory (`sysctl hw.memsize` on macOS, `MemTotal` on Linux; `--memory-gb` overrides), each model's weights (safetensors, or every GGUF shard) and its layout (`config.json`, or the GGUF header's block, head and key/value widths), and any `dial reliability check` reports recorded for it. It loads no model and makes no network calls, so it works before any runtime is installed. Flags: `--context <tokens>` (default: the configured context, else 32768; capped by the model's native maximum), `--kv-bits <2|3|4|6|8>` (estimate a quantized KV cache; default fp16; llama.cpp serves only 4 and 8), `--memory-gb <GiB>`, and `--json`. Each row shows weights, KV cache at the requested context, resident total, the largest context that stays within the comfortable budget, and recorded reliability. Estimated resident size is weights + KV cache + 1.5 GiB runtime allowance + 5% of weights. A model is `fits` at or below 60% of RAM, `tight` up to 75%, and `wont_fit` above that; `unknown` when memory cannot be read. The same estimate sizes `llama-server --ctx-size` when Dial launches a GGUF model without a configured context window, so llama.cpp does not preallocate a native window the machine cannot hold. Suggested downloads are listed by RAM tier and are not measured on this machine. Recorded reliability is shown only as `passed/total` with its age; reports older than seven days are marked stale, and the column never certifies coding accuracy. The JSON output (`models`, `suggestions`, `memory_bytes`, `memory_source`, `context_tokens`, `kv_bits`) is the same data as the table.

Use `/model defaults` (or press `d` in `/model settings`) for direct access to shared context
defaults. This opens in global scope; switch scope for a project-specific default.
`/settings` → Model → Context offers **Current model context**, **Cloud context default** and
**Local context default**. Each accepts `auto` (the default) or a token cap from 2,048 to 2,097,152.
Auto follows the selected model's catalog/downloaded metadata; unknown capacities fall back to 131,072 tokens.
ChatGPT discovery uses `max_context_window` when valid and larger than the standard `context_window`
default, so the picker and Auto budget expose the account's extended capacity instead of stopping at 272k.
Subscription capacities come from the account catalog and may differ from API model-card capacities.
A numeric current-model override takes precedence over the cloud/local default, and known model or
loaded-server capacities cap the result downward. Local defaults also cover loopback/LAN endpoints.
Picking a different model resets its current override to Auto while preserving both family defaults.
The window controls retained history and compaction; it does not send that many tokens on every
request or reserve that much model memory. Actual usage appears before the slash in the context meter.
Configure the same values in TOML, for example `context_window = "auto"`,
`cloud_context_window = 64000`, and `local_context_window = 16384`.
RPC clients can read the resulting token limit from `state.current_model.context_window`.

Anthropic discovery reads `max_input_tokens`; older catalogs with missing windows use
documented limits and bundled model metadata, including 1M tokens for Claude Opus 5.5 and
Sonnet 4.6. This fallback also works before discovery has populated the catalog cache. The status
meter and compaction share this resolved window. Explicit user caps remain authoritative;
custom endpoints use their own reported limits rather than official Anthropic fallback capacities.

**LoRA indicators.** `/improve models` is the dedicated learning model picker. It has a LoRA column: `unverified` for a local MLX model whose architecture
the installed mlx-lm implements (a static check of `config.json`, not proof of trainable adapter targets), `unsupported` when Dial’s adapter probe rejects it, and `-` for models another server runs. The main model distinguishes awaiting training,
training, paused for coding, evaluating, accepted vN, loading, loaded, used on last response, and request failed.

Local training yields to a new coding request at a safe step boundary. Dial saves adapter weights,
optimizer state, RNG state and the batch cursor, exits the training process to free GPU memory,
and hands compute to the coding turn. Idle chats unload their local models when the paused trainer
requests compute back; training resumes the same candidate and remaining iterations automatically.
The currently admitted adapter stays in use until the candidate passes evaluation. Dial allows
two seconds for cooperative handoff before terminating the training subprocess. `/improvement`
and `dial improve jobs` show the current phase and iteration progress. Operator stop also cancels
the idle wait. Resume occurs within the running improvement cycle; restarting a stopped or crashed
cycle does not automatically recover its unfinished candidate. Older already-running workers can
be stopped from the compute menu and restarted with the updated binary.

Open `/compute`, or **Settings → Setup → Compute & background work**, for a live menu of compute
ownership and processes across all projects. **All**, **Models**, **Background**, **Services** and
**Tools** tabs separate model servers, capability checks, improvement jobs, services and tool subprocesses.
Live processes and the compute owner appear green, including models still loading. Process rows show
PID, CPU use and memory in decimal GB. On macOS this uses physical footprint, including compressed
and GPU-backed allocations, with RSS as a fallback. The header totals Dial processes and sessions,
shared services, and their combined memory; shared services are counted once. Process details show
RSS separately. These observational totals are not a measurement of the whole machine's memory use.
Use Left/Right or Tab to switch sections, Enter for details, and **x** to stop/unload a process or
remove and disable a background job. Saved model weights, adapters and session history are preserved;
models reload on their next use. Orphaned model servers from older Dial versions are included too.
Pause/Resume background work and Start/Stop controls remain available. While waiting for compute,
Ctrl+, opens these controls directly. Status refresh and job controls run off the terminal thread.

**Compute locks** in **Settings → Model → Local worker** defaults to on. Foreground sessions share
the lock, so local models run side by side across Dial instances and never wait on each
other; only background training, verification and maintenance take it exclusively, and they yield
to every foreground request. Turn it off (`compute_locks = false` in TOML) to run background work
concurrently with sessions too, without acquiring or waiting for the lock. This is a per-configuration
policy: other sessions and already-running workers retain their own settings; restart background
workers to apply a change. Concurrent work can exhaust RAM/GPU memory. Explicit background pause,
stop and cancellation controls remain active; data-integrity locks are not disabled.
The [Omni decision server](model-routing.md#unified-decision-role) runs separately: start
`llama-server` in the foreground with idle sleep enabled. Dial does not manage its lifetime.

Idle chats keep Dial-managed main and role models loaded for short follow-ups. Once the turn
and its child agents finish, [timed eviction](model-downloads.md#keeping-installed-chat-models-ready)
(default 120 seconds per server) or queued work requesting compute can release them.
The next request reloads its model. Browsing Models, Model Roles or Compute does not unload resident models. `/model restart`
and explicit compute actions can release a model; verification and evaluation also yield for coding requests.
If training does not acknowledge a pause within two seconds, Dial terminates its subprocess and
resumes from its last committed step later. A checkpoint is committed at every step, so only an
unfinished step may need repeating. **Stop job now** targets a verified detached background worker
and its child processes, preserves the admitted adapter, and abandons that unfinished cycle; it
never terminates a foreground chat. This also provides recovery for older workers without preemption.

**Changing model settings mid-session.** Saving settings rebuilds the agent between turns, never during a request. The running local server is handed to the rebuilt agent and reused while the model, adapter, steering, `[local_runtime]`, tool grammar and (for GGUF) the context window that sized `--ctx-size` all still match; any difference relaunches it on the next request. Sampling and prompt settings therefore apply on the next turn without reloading weights.

A failed capability probe overrides the static architecture check; only a successful probe can show
awaiting training. Architecture support alone never claims LoRA compatibility.
Ordinary startup and model browsing do not consult learning records or show LoRA controls. Use `/improve models` for explicit capability verification, and `/improve settings` for learning preferences. Unverified models stay unverified until an explicit F6 check or improvement
work needs the capability probe. Results and reasons are saved in each model's private project store
and reused across restarts. F6 runs a check with diagnostics after runtime/model changes under the shared
compute lock. Verification loads the model/tokenizer, selects architecture-compatible linear
projections, performs a rank-one gradient
update on a short prompt, and checks that a saved/reloaded adapter preserves output. The temporary
adapter is discarded. Ordinary attention keeps query-only targets; hybrid, recurrent, and fused blocks
use compatible output or other linear projections. Training and adapter validation share this selection.
Old probe results are rechecked on the next explicit verification or improvement run.
The managed Python worker updates with the binary; explicit custom worker paths are preserved.
Verification does not establish that a full training run will fit memory or improve quality.
Accepted means the gate admitted the version; loaded requires the local server's startup generation
check; used requires a successful, uninterrupted model response with that adapter. Runtime evidence
is session-local and clears when the server is released. Training/evaluation indicators require a live
worker lock, so a crashed worker cannot leave a permanent busy label. Disabling future training does
not hide an already accepted adapter. `/improve` shows the runtime adapter path, latest LoRA gate
decision and baseline/candidate scores, plus the last training skip reason. Scores measure the gate's
tasks; successful adapter use alone does not prove improvement. Once the learning loop has probed
the model, its recorded capability replaces the static architecture check.

`/providers` can add a custom endpoint, set/remove a URL-scoped API key, and choose a model. OpenRouter
also offers **Sign in with OpenRouter** (PKCE), which creates a user-controlled API key without asking
you to paste one. Dial checks that key against OpenRouter's protected `/api/v1/auth/key` endpoint
before saving. The option appears only for OpenRouter's official endpoint, so a generated key is never
forwarded to a custom gateway.

`/providers` lists every bundled hosted provider, such as OpenCode Zen and Go, Cerebras, Together or
Fireworks, not only the ones probed by default. A provider without a credential shows as **not set
up** and makes no network request; choose **Set API key** or set its environment variable (the row
names it), and the next scan lists its models. Sign-in providers, templated endpoints (Snowflake,
Cloudflare AI Gateway) and agent protocols keep their own setup. A sign-in provider (for example
GitHub Copilot, Cursor or GitLab Duo) that is not signed in still lists its bundled models when its
credential variable is set (`COPILOT_GITHUB_TOKEN`, `CURSOR_ACCESS_TOKEN` or `CURSOR_API_KEY`,
`GITLAB_TOKEN`) or a key is saved for its base URL; the row names the variable, and the first
request verifies the credential.

Snowflake Cortex and Cloudflare AI Gateway use Anthropic's Messages protocol at the routes their
providers document, whether you use a key or sign in: `https://<account>.snowflakecomputing.com/api/v2/cortex/v1/messages`
with `Authorization: Bearer <PAT or OAuth token>`, and
`https://gateway.ai.cloudflare.com/v1/<account>/<gateway>/anthropic/v1/messages` with the gateway token
in `cf-aig-authorization: Bearer <token>` (for gateways with stored provider keys or unified billing).
The Snowflake account comes from the `snowflake_account` setting, then `SNOWFLAKE_ACCOUNT`.

When entering OpenAI or Anthropic API keys, Dial checks them against each provider's model-list
endpoint before saving; this is metadata, not an inference call. OpenAI uses bearer authentication;
Anthropic API keys use `x-api-key` and `anthropic-version`. Other custom endpoint keys are saved
without an online check. Environment credentials take precedence over saved API keys. Saved keys are
**owner-private plaintext** in `credentials.json`, not an OS keychain; they are never written into
TOML or rendered back into the UI. Failed discovery keeps cached models marked unverified.
RPC clients see custom endpoints saved in the configuration under `auth_providers.endpoint_keys`
and save or remove their keys with `login`/`remove_api_key` using `api-key:<endpoint id>`; the
destination URL always comes from the saved configuration, never from the client.
Remote routes use the declared protocol: OpenAI-compatible chat completions, Responses, Anthropic
Messages, Gemini or Ollama native streaming. Both **ChatGPT subscription** and **Claude subscription**
have dedicated OAuth sign-in flows and use their respective official inference APIs.

When a provider asks you to finish OAuth sign-in in the terminal, keep standard output connected
to the terminal. Dial refuses to start this flow with redirected output and does not send the
authorization link or device code to standard error.

**Antigravity CLI (`agy`).** This separate provider runs `agy` locally over ACP. In **Full auto**
or **YOLO**, Dial selects `agy`'s native **Auto** mode if the CLI advertises it and the chat is
not in Plan mode, sandboxed, or subject to Dial deny rules or tool hooks. Auto approves routine
edits and safe commands; `agy` can still ask before irreversible actions. Dial does not use
`agy`'s permission-skip flag. Other approval modes keep the CLI's starting mode, and permission
requests that `agy` emits still come to Dial for a decision. The transcript shows tools run by
`agy`, including edit previews when the CLI supplies a diff. These entries report what `agy` did;
they do not run a Dial tool or create a Dial checkpoint. Plans and permission denials remain
status notices. Only ACP thought chunks count as model reasoning.

**Use your ChatGPT/Codex subscription.** Restart Dial, open `/providers`, select **ChatGPT
subscription**, and choose **Continue with ChatGPT (add account)**. In the browser, authorize Dial
to use your ChatGPT plan. Return to Dial, open `/models`, and assign an account model to the main
role. Eligible plan access and shared limits are controlled by your account; the model catalog is
not an entitlement check, and your first completed inference request verifies access. Manage Dial's
permission and limits in [ChatGPT Settings → Usage](https://chatgpt.com/settings/usage).

Browser sign-in receives the authorization on local port 1455. Dial uses device-code sign-in
instead when that port cannot be bound (for example another Codex or Dial sign-in holds it) or when
the session is reached over SSH (`SSH_CONNECTION`, `SSH_CLIENT` or `SSH_TTY` is set), where the
browser on your own machine could never reach the remote callback. It shows
`https://auth.openai.com/codex/device` and a one-time code to enter there from any browser, then
waits up to 15 minutes for approval. Cancelling the sign-in stops the wait. The same workspace and
identity checks apply to both paths.

The provider menu lets you choose a saved workspace, sign in again, or sign out. Signing out tries to
revoke the sign-in remotely, then removes the account and its cached model list from Dial; use
**Continue with ChatGPT (add account)** to add it back. Dial refreshes
rotating tokens under a cross-process lock. A plan change (for example an upgrade) needs no new
sign-in: model discovery (startup, **F5**, `/providers`) renews an access token older than ten
minutes, and a request the account refuses (HTTP 401 or a usage/plan limit) renews the sign-in
once and retries when the renewed token names a different plan. Sign-in continues if you close the provider panel; use
**Cancel pending sign-in** in its menu to stop it. OAuth credentials are stored in owner-private,
atomic `chatgpt-accounts.json` storage under Dial's user directory (plaintext, not an OS keychain),
separately from API keys and editable project files. Requests use the ChatGPT Codex Responses
endpoint at `chatgpt.com/backend-api/codex/responses`, include the account ID, and never fall back
to an API key. A partial or failed response never releases its tool calls. Dial follows OpenAI's
[Sign in with ChatGPT flow](https://developers.openai.com/siwc/token-sharing-open-source). Existing
accounts created by Dial's older login flow must sign in again. Legacy
`https://api.openai.com/v1` ChatGPT endpoint settings are migrated to the Codex backend on load.

When no account is pinned, the picker and `--models` verify the catalog account against the
active sign-in. A project selection follows the default account rather than authorizing a new
account ID. A ChatGPT helper without a pin inherits the main ChatGPT account. To keep an exact
account, use a global selection. A private global `chatgpt_accounts.allowed` list takes precedence,
including an empty list that denies all accounts.

If a picker entry is stale, select the intended account in `/providers` and refresh the picker.
For an unauthorized `account_id` in older project settings, remove that field to follow the
default account, or ask the operator to authorize the intended account. Signing in again does
not override a policy restriction.

Selecting the separate `openai` provider uses API-key authentication, even while a ChatGPT account is
signed in. Signing into ChatGPT does not change the credentials used by `openai`.

`retry.rotate_accounts` permits automatic ChatGPT failover only for unbound requests with
portable history. A successful account selection stays pinned on that backend for subsequent
requests. Session/cache identities and native Responses history are account-scoped: native items
(encrypted reasoning, compaction state) are never replayed to another account, endpoint,
credential or model. Earlier turns owned by anyone else are sent in their portable form (text and
tool calls) instead, so a refreshed OAuth token, a rotated pooled key or an account switch keeps
the conversation going at the cost of native reasoning continuity for those turns. Rotation also requires compatible cached model capabilities
unless an explicit configured model profile supplies the request contract. Account allowlists and
native replay validation still apply.

Other OAuth providers can store several grants. Each grant is one account, keyed by its account ID,
else its email, else `account-N`. The first account added is active. Selection is per session and
sticky: a session keeps its account until a failure rotates it. On a rate limit, quota exhaustion,
or a rejected credential, the failed account cools down for its retry-after time (or the default
cooldown) and the session moves to the next usable account in key order, when
`retry.rotate_accounts` is enabled. When every account cools down, the request fails with the
provider's error. Refreshing a grant holds a per-account file lock, so concurrent processes refresh
one at a time and reuse the result. Existing single-grant `oauth-<provider>.json` files load as a
one-account store and are rewritten in the multi-account shape on the next save. The ChatGPT
`chatgpt-accounts.json` file already uses that shape and is unchanged.

Manage those accounts from `/providers`. For an OAuth provider with a stored grant, choose **Manage
<provider> accounts**: each account has **Use** (make it the account new sessions start on) and
**Remove** rows, and **Add another <provider> account** starts a sign-in that adds one more grant.
Removing the last account deletes the provider's grant file, as **Sign out of <provider>** does. The
same operations are available from the shell: `dial auth accounts <provider>` (or
`dial auth accounts <provider> list`, with `--json` for scripts) lists accounts and marks the active
one and any cooling down, `dial auth accounts <provider> select <key>` makes an account active, and
`dial auth accounts <provider> remove <key>` removes one. Use the keys that `list` prints. ChatGPT
accounts are managed in its own rows above and are not part of these commands.

Dial combines the account model list with visible models in a recent local Codex model metadata
cache when a newer Codex client than the version Dial reported wrote that cache, so newly released
models can appear before the account list catches up. Those additions are labeled **Codex
catalog**; their first completed request verifies account access. A cache from the same or an
older client adds nothing: a model the account list no longer returns is no longer offered.
Dial reads model metadata only from Codex and uses its own OAuth credentials for every request.

The ChatGPT backend lists and serves newer models only to a recent enough Codex client, so Dial
reports the newest of the Codex release it was built against, the latest published `@openai/codex`
release and the `client_version` in a recent local Codex model cache. Model discovery checks the
npm registry at most once a day and caches the answer in Dial's private cache directory; a failed
check keeps the previous answer.

For ChatGPT models, `/reasoning` shows the current and supported levels. Use `/reasoning high`,
`/reasoning max`, or another advertised level to change it; `/thinking high` is an alias. Choices
persist per model in this project's settings and are sent through the Responses reasoning field.

**LM Studio.** Dial reads LM Studio's native model list (`/api/v0/models`, loopback or LAN hosts only) to show
whether each model is `loaded` (with its real context length) or `loads on first use`, and identifies
embedding models for the embedding role rather than chat. LM Studio loads a model on demand with a
context length of its own choosing, which can be smaller than the model's advertised window. Dial asks the server
what is actually loaded and plans compaction and the context meter against the smaller number. A model
LM Studio refuses to load (memory guardrail, unsupported architecture) is reported with the server's own
message; load it in LM Studio first, with a smaller context, or choose another model. Larger models need
LM Studio's own resource limits to allow them; Dial cannot override those.

**llama.cpp and Ollama.** The same runtime check covers them: llama.cpp's `/props` reports the per-slot
context it serves (`-c` divided by `--parallel`; its `/v1/models` lists only the training context), and
Ollama's `/api/ps` reports the context a running model was loaded with. For a model Ollama has not loaded
yet, `/api/show` supplies its trained context as a planning bound, not a measured loaded capacity.
Automatic context leaves `options.num_ctx` absent so the host retains its own loaded/default window;
an explicit Dial `context_window`, `local_context_window`, or model-profile context limit sends it.
Adjust Ollama's model configuration or `OLLAMA_CONTEXT_LENGTH` when the host's default is too small.
Memory-fit advice never silently replaces that host setting.

**Ollama model profiles.** A `provider = "ollama"` profile accepts `local_sampling` keys `top_k`, `min_p`,
`seed`, `repetition_penalty` (sent as `repeat_penalty`), `repetition_context_size` (`repeat_last_n`),
`presence_penalty`, `frequency_penalty` and `stop`, all sent in `options`; other local sampling keys are rejected.
`keep_alive` (`"30m"`, `"2h"`, `300`, `-1` to keep the model loaded) controls how long Ollama keeps the model
resident between requests, avoiding a reload after Ollama's default few idle minutes.

**One request at a time.** A model server on this machine or the LAN (Dial's own runtime, or an endpoint on a
loopback, private-range or `.local` host) receives one model request at a time across the main agent and
workers, so parallel requests neither queue inside a single-slot server nor evict each other's prompt cache.
For a server started with several slots (for example `llama-server --parallel 4`), raise it with
`task.provider_concurrency.<provider> = 4`.

Use any OpenAI-compatible server instead of the local MLX model (LM Studio, Ollama, llama.cpp, a hosted API): `dial --endpoint http://localhost:1234/v1 --api-key-env KEY -m <model-name>`. Weight updates need the local MLX model.

## Model request facts

A row's optional `f` list records request rules the provider documents for that exact model.
Dial applies them only to the matching record; a missing fact keeps the generic request. Sampling is
the exception for Claude: a Claude model with no record, or without `sampling`, gets no sampling
controls, because newer Claude models reject them and can be discovered before their record ships.

| Fact | Meaning |
|---|---|
| `sampling` | Sampling controls are accepted when the thinking mode permits them. Claude models need this fact. |
| `no-sampling` | `temperature`, `top_p` and `top_k` are rejected, so they are never sent. Applies to any provider's record. |
| `thinking-always-on` | `thinking: {type: "disabled"}` is rejected; thinking off omits `thinking` and uses `low` effort unless an effort is set. |
| `thinking-off-between-tools` | Disabled thinking is rejected; thinking off sends `{type: "between_tools"}` and caps effort at `high`. |
| `thinking-off-up-to-high` | Disabled thinking is accepted only at effort `high` or below, so thinking off caps effort at `high`. |
| `summarized-thinking` | Thinking text is omitted by default; requests to `api.anthropic.com` ask for `display: "summarized"`. |
| `native-compaction` | Messages on-demand compaction (`compact-2026-09-04`) is supported. For a first-party `api.anthropic.com` route, `Backend::native_compaction_capability` reports native Anthropic compaction when `compaction.native_models` declares no models. |

`claude-haiku-4-5` declares no effort levels: the model rejects `output_config.effort`.

Bundled IDs are case-sensitive when a provider lists multiple spellings. Use the exact ID; case-insensitive lookup is available for unambiguous spellings. The Fable 5.2 card follows Anthropic’s [model specifications](https://platform.claude.com/docs/en/models/fable-5-2/overview) and [migration guide](https://platform.claude.com/docs/en/models/fable-5-2/migration-guide).

When no live row is cached, Dial resolves bundled metadata by the selected endpoint, not just the provider label. Live reasoning declarations apply only on the route and account that listed the model. The Claude subscription fallback includes Fable 5.2; a fallback entry is not a guarantee of account access.

### Review inconsistent token limits

Some upstream cards publish a maximum output (`o`) greater than their reported context (`c`). To list every affected provider and exact model ID, with both values, run this from the repository root:

```sh
jq -r '.models | to_entries[] | .key as $provider | .value[] | select(.c > 0 and .o > .c) | [$provider, .id, .c, .o] | @tsv' crates/dial-llm/src/llm/auth_state/catalog/models.json
```

Treat these rows as review candidates, not automatic corrections: check whether the provider reports an input-only limit or a combined window before changing either value.

## Reasoning effort wire mapping

A model's `m` (`reasoning_effort_wire`) map sends a declared effort under a provider-specific name, for example Inception's `minimal` → `instant`. The mapping applies to every request that carries an effort value: chat-completions `reasoning_effort`, Responses `reasoning.effort`, Gemini `thinkingLevel`, Bedrock `output_config.effort` (Claude) or `reasoning.effort` (effort-mode models) and Ollama `think`. Efforts without an entry send their Dial name unchanged.

## Local MLX runtime tuning and cost accounting

**Local MLX runtime tuning.** `[local_runtime]` sets optional MLX-LM server flags for Dial-owned text models: `draft_model` (speculative decoding with a draft model; empty disables), `num_draft_tokens`, `kv_bits` (2, 3, 4, 6 or 8; KV-cache quantization), `kv_group_size` (32, 64 or 128) and `quantized_kv_start`. Each `"auto"` value leaves the mlx-lm default. A model profile may set its own `local_runtime` table, which replaces the global one for that model. While a draft model is set, tool grammar, thinking control and activation steering are disabled; steering is bypassed with a notice rather than failing. Quantized KV caches disable request batching, and quality loss below 8 bits can be severe: with mlx-lm 0.32 and Qwen2.5-7B-Instruct-4bit, `kv_bits = 4` produced corrupt output once a prompt passed `quantized_kv_start` (upstream server, independent of Dial), while `kv_bits = 8` answered correctly. Prefer 8 and measure anything lower. Vision models reject these settings because MLX-VLM does not accept them. `dial benchmark` accepts the same values as per-configuration overrides (`draft_model`, `num_draft_tokens`, `kv_bits`, `kv_group_size`, `quantized_kv_start`), applied only to MLX providers and recorded in its settings output. Keep a draft model only when the benchmark shows a gain.
`/cost` separates main and worker usage, logical requests and actual transport/retry attempts, with
per-model and usage-report coverage. Observed priced spend includes accepted maintenance/helper replies,
including discarded results; unknown prices or missing usage stay explicit rather than becoming free.
Each role and model also shows a cache hit rate: prompt tokens read from the provider's prompt cache
as a share of all prompt tokens. A provider that sent no cache fields shows "not reported", never 0%;
when only some responses reported them the rate is a lower bound and says so. When a main-agent
request's prompt did not extend the previous one, `/cost` also lists these prompt cache restarts by
cause: model switched, instructions changed, tool list changed, or earlier messages rewritten
(compaction or pruning). This is Dial's own comparison of consecutive requests, not a provider
measurement.
Subscription counters are observed activity, not an invoice or quota forecast. Reasoning may overlap
output and must not be added twice. The live ledger is not a reconstructed cross-process billing total.
