# LLM transport behavior

HTTP construction policy is explicit in the existing LLM owner: redirect handling, environment
versus direct proxy routing, whole-request deadlines versus streaming patience, and cancellation.
Construction installs TLS before use. Provider clients refuse redirects; unauthenticated model
catalog discovery retains its explicit ten-redirect limit. Guarded web DNS/resolvers, provider
authentication and WebSockets retain their specialized owners.

Streaming parsers bound bytes and inspect patience between reads. They cannot interrupt an
arbitrary blocking `Read`; network callers must supply the cancellation-aware reader, which polls
below TLS and enforces the shared patience clock. A parser byte cap alone is not a deadline.
Stop also interrupts the wait for DNS. An outstanding lookup may finish in the background,
but its result cannot start a connection after cancellation.

Native Anthropic streams report generation when the first content block opens, even if
thinking text or tool arguments are buffered. Pings alone do not start generation.

The shared LLM layer provides bounded streaming, provider-aware error classification, retries, and request budgeting. Context-overflow classifications are kept attached to errors before any header redaction so compaction remains reliable. HTTP 413 is classified as a payload failure unless the body identifies a token/context limit; it must not trigger token compaction merely because its status is 413. oMLX's "prefill memory guard rejected this prompt" refusal (prefill would exceed the server's memory ceiling) is classified as context overflow, as an HTTP body or a stream error, so the turn compacts and retries a smaller prompt instead of failing.

`[retry]` settings bound attempts and delays. Unhinted retries use bounded exponential backoff
starting at no more than two seconds, with up to 25% positive jitter; the doubling stops at 60
seconds per attempt, and every wait is capped by `retry.max_delay_secs`. Explicit `retry-after`, `retry-after-ms`, and `x-ratelimit-reset[-ms]`
delays replace the automatic interval instead of being inflated to five minutes. A hint beyond
the configured cap stops the request rather than silently retrying earlier than requested.
Provider retry notices distinguish a provider hint from automatic backoff; the reported delay is scheduled, not elapsed time.
Window-reset headers remain quota information, not mandatory waits. A throttle (including HTTP
529) remains distinct from account quota exhaustion. Configured failover retains its shorter
wait policy. Incomplete/truncated streams are discarded and retried within the same attempt
bounds; partial tool calls are never executed. Claude usage polling shares this retry policy.

Rate limits also establish a process-local cooldown for the same protocol, endpoint, model and
credential. A later request on that route checks the server hint (or the initial backoff when no
hint was sent) before dispatch. If the wait cannot fit the configured delay, remaining retry budget
or remaining request timeout, Dial returns a rate-limit error without sending that request.
Different credentials and routes are not held by that cooldown. Separate Dial processes do not
share cooldowns, and requests already in flight are not stopped.

For local OpenAI-compatible chat endpoints, Dial sends a completed tool call and its matching
result in the next inference request, including any `reasoning_content` emitted by the model.
Whether the runtime uses that reasoning or reuses a cached prefix depends on its chat template
and cache policy. Dial avoids copying the conversation just to normalize an already compatible
system-message layout; this does not change the wire prompt or add mid-stream result injection.
A response carrying `x-should-retry: false` is not resent: the request fails at once. The failure
keeps its class, so API-key and OAuth account rotation and a configured fallback model still apply.

Native replay is owner-scoped. Responses items replay only to the account/endpoint/credential (and,
for compaction state, the model) that produced them, Anthropic signed blocks only to the host that
produced them, and Gemini function-call parts only with a verified signature for the endpoint and
model. Anything else is sent in portable form: text and tool calls, with Gemini tool turns from
another route replayed as plain text so no signature is invented. A tool call cut off by the
output limit is dropped and reported as `length` on every transport, so the turn raises its output
budget instead of failing. Chat-completions finish reasons such as `max_tokens`, `model_length`
and `model_context_window_exceeded` map to `length`; `error` and `network_error` are incomplete
streams and retried. A streamed Responses `context_length_exceeded` is a context overflow, which
compacts instead of resending the same prompt.
Gemini keeps partial answer text on an output-limit stop but drops unfinished calls from both
the reply and its replay history. Proxied Gemini streams surface provider errors inside the
response envelope just as direct streams do.
Anthropic and Bedrock can stop at the output limit with a content block still open. That reply is
complete but truncated, not a dropped stream, so it is not resent unchanged. On Anthropic this holds
even if the connection closes before `message_stop`. An open block with any normal stop reason is
still an incomplete stream.
Sonnet 5.6 has a documented [128K output limit](https://platform.claude.com/docs/en/models/sonnet-5-6/overview).
Recovery respects profile and live limits and remaining context. When no further increase fits,
Dial asks for a smaller complete call rather than running the fragment.
On Responses, an unfinished function item is discarded on a token-limit stop even if its `output_item.done` arrived without arguments. A normal completion still rejects an unfinished call. An explicit refusal in a completed Responses message ends the turn without executing or replaying its tool calls. On local Chat Completions routes, text that looks like a tool call cannot override truncation or filtering. An explicit Chat Completions refusal or `content_filter` stop ends the turn instead of prompting for a missing answer or tool.

While a turn is running, `/retry` skips the remaining provider retry wait and requests the next
attempt immediately, including any remaining server-requested delay. It does not cancel the turn,
queue a follow-up, or add retry attempts. With no pending provider retry wait, it reports that
explicitly and does nothing; requests made during active inference are not saved for later waits.
The command takes no arguments. When idle, `/retry` keeps its existing meaning: retry the last
failed, unanswered turn.

Streaming reads have bounded raw and line sizes. Reasoning markup leaked into visible text is routed to reasoning events where recognized, and tool-call markup is kept out of user-visible output. If neither the configuration nor model metadata gives a context window, Dial budgets 131,072 tokens for remote requests. This does not change the provider's capacity. Image inputs are resized to model limits before transmission. Provider-specific OAuth credentials are refreshed per request/retry, without exposing secrets in errors.

When a local Inkling reply starts with a model message frame, Dial routes its thinking frame to reasoning and its text frame to the answer. The channel markers are not shown or replayed as answer text.

For other local Chat Completions models, Dial learns the reasoning markers from the model's own chat template. It renders the template with a short made-up conversation and reads the text around the reasoning, which neither runs the model nor loads weights. The template comes from the model's files (Dial's runtime, or a model LM Studio downloaded on this machine) or from llama.cpp's `/props`. File-based markers are read again when the file changes; `/props` is remembered for the life of the process. Only the very start of a reply is checked:

- A block between the model's own markers (`<|channel>thought` … `<channel|>`) goes to reasoning.
- When the server dropped the special tokens and left the line between them (`thought` and a line break), exactly that line is removed.

`<think>`, `<thinking>` and Inkling frames keep their built-in handling. That is also all that applies when no template can be read (Ollama, vLLM, an LM Studio server on another machine), when it does not render, or when its markers also appear around answers. If several downloaded variants of one LM Studio model disagree, none is used.
Dial's managed MLX-LM server recognizes an Inkling tool call from the checkpoint's generated control-token IDs, matching the recipient and JSON `name` against an offered tool. A complete native call uses the selected approval policy. If a server returns the call as ordinary answer text instead, the text-recovery rules below apply. System-prompt instructions cannot grant tool permissions.
A complete thinking or text frame may precede a native tool call. Text in that frame stays in its original channel; quoted examples and incomplete frames do not qualify as native calls.

Native first-party Anthropic client-tool definitions set `eager_input_streaming: true` so
large code arguments can arrive incrementally rather than waiting for server-side JSON buffering.
Nonstreaming and cache-warm requests keep the same definitions; proxies keep their existing wire
format. Dial still accumulates and validates complete arguments before admitting a tool call;
partial or truncated JSON never executes. Client-observed silent gaps do not establish provider
inactivity, and fine-grained delivery alone does not reduce generated tokens or prove faster work.
Anthropic Messages tool schemas omit top-level `oneOf`, `allOf`, and `anyOf`, which the endpoint
rejects. Property schemas and runtime validation of tool actions are unchanged.

Text/reasoning recovery of tool calls is limited to local/private endpoints and names offered
in that request. A fenced JSON example embedded in prose is not executable. Recovered calls
keep their text origin in both the main session and delegated work. Full auto, Ask first and
Edit freely require one-time confirmation; Read-only refuses them, including recovered reads.
Only an explicitly selected `yolo` mode accepts eligible recovered calls without that prompt:
text that resembles an intended call can then cause a real action. Recovered calls never save
or consume reusable grants or take speculative or batch approval shortcuts. Explicit denials,
cancellation, plan restrictions and separate human-only approvals still apply.

Logical-request recovery preserves one-shot model profiles, local hints and reasoning controls
across rejected attempts, without making them defaults for later requests. Codex WebSocket streams
that stall, like incomplete streams, select HTTP Responses streaming on the next exchange for that
session/account/model. Remote stall recovery stays inside the transport's bounded retry policy;
the agent does not race it with a second silence-cancellation clock. Neither path replays
completed tools. User cancellation remains interruption, not a transport-fallback signal;
history/account validation and retry bounds still apply. Codex and GitLab Duo Agent
WebSockets honour the same `ALL_PROXY`/`HTTPS_PROXY`/`HTTP_PROXY` and `NO_PROXY` settings as HTTP
requests through an `http://` CONNECT proxy (other proxy kinds fail with a clear error; Codex then
uses HTTP streaming); loopback and LAN hosts are reached directly.

Model requests to a remote host reuse a warm connection instead of opening a new TCP and TLS
connection for every request. A connection returns to a process-wide pool only after its response
was read to the end with nothing left over and the request was not interrupted. The SSE reader reads
the few bytes that follow a stream's final event, for at most 250 ms. The next request to the same
origin borrows the connection with its own cancellation and silence limits. A borrowed connection
is probed again before use, and an idle one is dropped after 30 seconds. Connections to loopback
and LAN hosts, connections through a proxy, and agents with their own DNS resolver are never shared.

For GGUF startup failures, Dial reports the selected server executable and its stderr. An
`unknown model architecture` error means that llama.cpp build cannot load the architecture:
upgrade to a compatible build, point `DIAL_LLAMA_SERVER` at it, or serve the model with a
compatible LM Studio runtime and select that provider. The latest package-manager release
can lag architecture support; changing sampling or context size cannot fix it.

Copilot's `The requested model is not supported` rejection includes the selected model and
account-policy recovery guidance. A bundled model listing is not proof of account access:
enable the model in GitHub Copilot settings (and, where applicable, the organization policy),
or select an enabled model in `/models`. Dial never accepts model terms or enables billing
policies automatically. A nearby background-compaction notice does not by itself identify
compaction as the source of a foreground provider rejection.

## Hosted generation defaults

Ordinary hosted main and worker requests leave temperature and the output limit to the
provider unless you set them. Dial still reserves output space when planning context; that
estimate is not an optional wire cap. Explicit supported settings, bounded side requests and
recovery budgets still apply. Anthropic Messages requires `max_tokens`, and budget-mode Bedrock
thinking needs a paired allowance. A provider can still stop generation at its own limit.
Models recorded as `no-sampling`, and Claude models without a `sampling` record, do not receive
temperature or top-p through a gateway even when a profile requests them
([model request facts](provider-catalog.md#model-request-facts)).

## Local server request fields

Dial's local chat-completions requests (including LM Studio and other OpenAI-compatible endpoints
on loopback or private hosts) use a single initial system message. Leading system/developer
instructions are merged into that prefix; later and transient instructions are sent as user
messages at their original position. This avoids strict chat-template errors such as
`System message must be at the beginning` without moving guidance ahead of earlier history.
The projection changes only the outgoing request, not saved conversation history. Hosted
chat-completions routes and other API protocols keep their existing message handling.

Local-profile requests (`[assistance.local]`) add server-specific fields only when the route is a
locally served model (Dial's MLX runtime, LM Studio, Ollama, or llama.cpp on a loopback or private
host). Hosted routes never receive them, and a field already in the request body (an explicit
model-profile value) is never overwritten. Fields are sent only where the server's own docs or source
name them:

- llama.cpp `llama-server` (Dial-launched for GGUF models, the `llama-cpp` provider, or a recognised
  endpoint): `cache_prompt` and `id_slot` (`prompt_cache`; main session on slot 0, side requests on
  the last slot and workers on the others when the server has several slots: `/props`
  `total_slots` for endpoints, the launch layout below for Dial-launched servers),
  `return_progress`, `chat_template_kwargs.enable_thinking` (when `/props` `chat_template` reads
  it), and `presence_penalty` / `repeat_penalty` for loop recovery. Source:
  [server README](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md).
  `cache_prompt`, `id_slot` and `return_progress` are documented under `/completion`; the README
  says `/completion`-specific features are also supported on `/v1/chat/completions`. Replies'
  `timings` and streamed `prompt_progress` supply speed, cache and progress telemetry.
- Dial-launched `llama-server` layout: Dial runs `llama-server --help` once per binary path and
  process (offline, 5-second bound, a failure counts as an old build). When it lists
  `--kv-unified`, `--kv-unified-per-slot` and `--no-cache-idle-slots`, and the memory-fitted window
  W is known, Dial launches 2 slots over one unified KV pool: `--parallel 2 --kv-unified
  --kv-unified-per-slot W --no-cache-idle-slots --ctx-size W+R`, where the side reserve R is a
  quarter of W within 4096..=16384 tokens (never more than W). Each slot may use the whole window W,
  so the main session keeps its full context; the reserve lets a side request run without evicting
  the main prefix. If W+R does not fit the comfortable memory budget, or the binary lacks a flag,
  the launch stays `--parallel 1 --ctx-size W` as before (the main window is never reduced to make
  room). Why each flag: with `--kv-unified`, llama.cpp sizes every slot's context as the whole
  `--ctx-size` (without it, `--ctx-size` is divided by `--parallel`); `--kv-unified-per-slot` caps a
  slot at W; and with idle-slot caching on (the default), unified-KV builds clear every idle slot
  when a new task starts, so a request pinned to slot 0 would re-prefill each time. When a request
  needs more pool than is free, llama.cpp purges an idle slot (the side slot first if it is idle),
  so a main request up to W always fits. Sources: `src/llama-context.cpp` (`n_ctx_seq`) and
  `tools/server/server-context.cpp` (`n_ctx_slot`, `try_clear_idle_slots`, `cache_idle_slots`) on
  llama.cpp master, checked against Homebrew `llama-server` 0.7.0 (build 11669). Options and values
  are passed as separate arguments: llama.cpp matches option names exactly and rejects
  `--opt=value`.
- Dial's MLX runtime (`mlx_lm.server`): `chat_template_kwargs.enable_thinking` (when the model's chat
  template reads it), `presence_penalty` and `repetition_penalty`. Source: `mlx_lm/server.py` in
  [Dial's pinned MLX-LM revision](https://github.com/ml-explore/mlx-lm/blob/0c4c99192230f1943dd468d297f0b8a64ae7b7c2/mlx_lm/server.py).
- Dial's MLX vision runtime (`mlx_vlm.server` for vision checkpoints except `inkling2_loop`, which uses MLX-LM):
  top-level `enable_thinking`. Dial translates a boolean profile
  `local_sampling.chat_template_kwargs.enable_thinking` to that wire field; MLX-LM keeps the nested
  field. Explicit profile reasoning controls and an existing native request field retain priority.
  An unset choice stays unset, so the server's default still applies. This mapping does not force
  reasoning or create prose the model did not emit. Source: the installed mlx-vlm 0.7.6
  `server/request_normalization.py` and `server/generation.py`.
- LM Studio (OpenAI-compatible API): `ttl` (`keep_loaded_secs`; LM Studio applies it to
  just-in-time loaded models), `presence_penalty` and `repeat_penalty`. No request-level thinking
  switch is documented, so none is sent. Source: [LM Studio docs](https://lmstudio.ai/docs/developer).
- Ollama native `/api/chat`: `keep_alive` (`keep_loaded_secs`, opt-in), `think` (models with the
  `thinking` capability), and opt-in `options.presence_penalty` / `options.repeat_penalty`.
  Automatic context uses the host's loaded window without sending `options.num_ctx`; explicit
  Dial context limits still send it. Memory estimates are advisory only. Model unloading at exit
  applies only when Dial was explicitly asked to extend residency and loaded the model itself.
  Source:
  [Ollama API](https://github.com/ollama/ollama/blob/main/docs/api.md); the `thinking` capability
  name is from `types/model/capability.go`. Reply durations (`load_duration`,
  `prompt_eval_duration`, `eval_duration`, nanoseconds) supply load time and speed.
  A base URL ending in `/v1`, `/api` or `/api/chat` names the same server root for chat and
  model discovery. `think` levels are low/medium/high/max; `minimal` is sent as `low` and
  `xhigh` as `high`. Ollama Cloud (`ollama.com`) gets `options.num_predict` capped at 393216 (the
  output cap Ollama states for its cloud; larger values are rejected with HTTP 400) and no replayed
  assistant `thinking` field, which is not a documented `/api/chat` request field. A request with
  no user turn sends its last non-leading system turn as `user`, since Ollama otherwise only
  loads the model. A `length` finish with no output means the prompt filled `num_ctx` and is
  reported as a context overflow; in-stream errors keep a bounded server message and are
  classified like other providers' stream errors.

None of these fields has been measured against a live server by Dial's tests; the tests check the
request bodies built for each server.

For ordinary local-host agent requests, unset generation controls inherit the serving API's defaults
by omission, not by copying guessed values. This includes temperature, thinking,
residency and cache/penalty overrides. Explicit Dial settings still win; internal bounded requests
can retain their own limits. A host's API defaults need not be identical to every GUI chat preset.
Output is the exception: local main and worker requests send a finite allowance based on the
model's stated limit or [available context](configuration.md), not the server's default.
For a field Dial omits, the status bar (`temp … · out …`) and the `/policy` local request settings
show the value the server reports applying to it, marked `(provider)`: llama.cpp's `/props`
`default_generation_settings` and Ollama's `/api/show` Modelfile `parameters` (temperature, top-p,
top-k, min-p, output allowance; a negative count shows as `unlimited`). They are read once per
session. LM Studio's API reports no sampling defaults and an Ollama model without a `PARAMETER`
line reports none, so those fields show only `provider`; Dial does not substitute a server's
undocumented built-in value.

## Tool calls on local servers

For loopback and private Chat Completions endpoints without a pinned profile, Dial checks the
cached model listing for explicit `strict_tools` support (for example, `capabilities.strict_tools:
true`). Generic tools, JSON output support and model names are not enough. With
`assistance.tool_grammar` enabled, compatible functions get `strict: true`; prose stays free.
If the server rejects the strict field (HTTP 400/422), Dial can retry within the request budget
with the original schemas and remembers the refusal for that backend. Explicit profile settings
are never downgraded. Runtime validation, approvals and constrained repair remain separate.

- llama.cpp `llama-server`: Dial sends native `tools` on every request and leaves `tool_choice`
  unset (auto), with no `response_format`, `json_schema` or `grammar` on the first attempt. With
  Jinja templates on (`--jinja`, the default in current builds; Dial passes it to the servers it
  launches), llama.cpp parses tool calls itself and, for `tool_choice` auto, builds a lazy grammar
  that only constrains output once the model emits its tool-call marker, so plain answers stay
  free. A schema in the request would make that grammar non-lazy and force JSON, which is why
  `json_schema` is kept for the single repair retry. Sources:
  [function calling](https://github.com/ggml-org/llama.cpp/blob/master/docs/function-calling.md),
  [server README](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md), and
  the lazy-grammar rule in `common/chat-auto-parser-generator.cpp` (source, not docs).
- A server with Jinja off answers HTTP 500 `tools param requires --jinja flag`
  (`tools/server/server-common.cpp`). Dial treats that as fatal, not transient, and the error says
  to restart with `--jinja`. `/props` does not report whether Jinja is on, so it cannot be detected
  before a request.
- When `/props` `chat_template_caps` (see `common/jinja/caps.h`) reports `supports_tools` or
  `supports_tool_calls` false, Dial shows one notice per conversation suggesting
  `--chat-template-file` with a tool-use template. It reads only `/props` answers already fetched by
  local-server detection; this check sends no extra request. Older builds without
  `chat_template_caps` get no notice.
- `parallel_tool_calls` is sent only when a profile declares it. llama.cpp keeps it off by default
  and supports it only for some templates. The function-calling docs also warn that extreme KV-cache
  quantization (`kv_bits = 4`, q4_0) can substantially degrade tool calling.
- LM Studio and Ollama document native `tools` but no request field for grammar-constrained tool
  calls, so they get no first-attempt constraint; their repair retry uses `response_format`
  (LM Studio) or `format` (Ollama). LM Studio uses "native" tool use for models whose template
  supports it and a "default" prompt-based format otherwise
  ([tool use](https://lmstudio.ai/docs/developer/openai-compat/tools)); `GET /api/v1/models`
  reports `capabilities.trained_for_tool_use`, which Dial does not read yet.

## Subscription-provider transports

The extended dispatcher uses Dial's blocking protocol clients with bounded SSE parsing, cancellation,
retry/error classification, tool calls, and stream callbacks.

- **Copilot** picks the wire from the model id, because Copilot's `/models` listing carries none:
  Claude ids use Anthropic Messages at `{base}/v1/messages` (Bearer token), `gpt-5*`, `gpt-6*`,
  `oswe*`, `mai-*`, `grok-4.5`, `grok-4.6` and `grok-4.6-1m` use Responses at `{base}/responses`,
  and other models use Chat Completions at `/chat/completions`. Every route sends the Copilot
  identity/version headers, `X-Initiator` (`agent` unless the last message is from the user),
  `X-Interaction-Type`, and `Copilot-Vision-Request: true` when a user or tool message carries an
  image. Sign-in asks for a GitHub Enterprise URL or domain (leave it blank for github.com); an
  Enterprise sign-in uses the Copilot CLI app and sends its integration id, and the API base is the
  endpoint GitHub advertises for the account, else `https://copilot-api.<domain>`. A 403, or a 400
  "model not supported", is retried once with the CLI integration id, and the identity that worked
  is remembered for that token and endpoint; an integration id set by a header or
  `COPILOT_INTEGRATION_ID` is never retried. Without a sign-in, `COPILOT_GITHUB_TOKEN` supplies the
  bearer token, and the catalog lists Copilot's bundled models when it is set.
- **GitLab Duo** obtains a direct-access token from GitLab's `direct_access` endpoint and caches it
  for 25 minutes per GitLab credential (a 401 from the gateway drops it early). Claude models stream
  through the Anthropic proxy at `/ai/v1/proxy/anthropic/v1/messages`, Codex models through
  `/ai/v1/proxy/openai/v1/responses`, and other GPT models through
  `/ai/v1/proxy/openai/v1/chat/completions`. `duo-chat-*` aliases are translated to the upstream
  model ids the gateway accepts. `GITLAB_TOKEN` authenticates when there is no sign-in, and the
  catalog then lists the bundled models of both GitLab Duo providers.
- **Factory Droid** routes its explicit model map to Anthropic Messages, OpenAI Responses, OpenAI Chat
  Completions, or native Gemini SSE. It adds the WorkOS token as `Authorization: Bearer`, account/routing headers, stable
  conversation `x-session-id`, one `x-assistant-message-id` reused across retries, and Droid system
  identity; the OAuth access grant selects the regional API host and inference region.
- **Cursor** (`/providers` sign-in) runs Cursor's agent protocol over plain HTTP/1.1: a `RunSSE` stream of Connect frames carries the reply, and client messages (run request, tool results, heartbeats) go up as `BidiAppend` unary posts from a dedicated uplink thread, one post per message in order. Protobuf and Connect framing are shared with Devin (`crates/dial-llm/src/llm/connect.rs`), so no HTTP/2 or Node bridge is involved. Prior history is sent as JSON root messages because Dial does not keep a native Cursor transcript. Tool calls are handed back to Dial: each Cursor MCP call is returned as a Dial tool call and answered with a handoff notice, and Cursor's own shell/file/search tools are not served. Cursor-hosted approvals, questions, and plans are rejected, not approved. Inline images in the current user message are sent as Cursor selected images; images earlier in the history (or held only by URL) are replaced with a text placeholder. A `resource_exhausted` rejection that arrives before any output is retried once on a fresh conversation id, which later turns keep using; a fresh id that is rejected again is not rotated again, so real quota exhaustion still surfaces. Without a sign-in, `CURSOR_ACCESS_TOKEN` is used as the access token, and `CURSOR_API_KEY` is exchanged at `/auth/exchange_user_api_key` for an access token that is reused until shortly before it expires. This path has been covered by local fake-server tests only; it has not been run against a live Cursor account, so treat it as experimental.

Factory routing metadata uses an explicit model wire/upstream map. Unknown models fall back to
OpenAI Chat Completions and Fireworks. Since the provider currently has no persisted upstream-lock
state, requests report `registry_default` routing.

When replaying an Anthropic Messages chat, Dial uses the saved assistant text to repair a missing
text field when it can do so without guessing. A textless placeholder next to a tool call is not
another tool request: the call and its saved result stay in history. If a text block cannot be
reconstructed, Dial reports its position before sending the request and leaves the transcript intact.

## Remote idle limits and prompt-cache keys

- Eligible direct HTTP connections are shared across per-request agents after the previous response is fully consumed. The pool keeps at most four idle connections per origin and rejects connections idle for 30 seconds or more when borrowing them. Each request rebinds cancellation and silence controls. Loopback/LAN targets, proxies, and caller-supplied guarded resolvers do not share this pool. This is reuse after traffic, not a hosted-model startup ping or preconnect.
- `remote_model_idle_timeout_secs` defaults to 60 seconds for remote routes (ChatGPT, Anthropic, and OpenAI-compatible hosts that are not localhost or LAN). It bounds the wait for the first event and silence between events. Only actual stream progress resets it; keep-alives do not, with one exception: once a native Anthropic stream has sent `message_start`, `ping` events and thinking updates without text reset it for up to 10 minutes after the last real progress. Anthropic may buffer a large tool call's arguments and send only pings (every 30 seconds) until the call is complete, so a long `write` must not be cut off and replayed identically. A thinking block whose text is omitted, and the gap before the first content block, stream the same way. Pings are not guaranteed to repeat during these gaps, so after `message_start`, outside an open text block and before `message_delta`, silence is bounded by the 5-minute reasoning patience (or `remote_model_idle_timeout_secs`, if longer). Pings before `message_start` never reset it.
- Reasoning models served over OpenAI-style protocols think silently: Chat Completions sends only its role preamble and Responses (HTTP SSE and the Codex WebSocket) only `response.created` and the reasoning output item, then nothing until the answer or a reasoning summary. Once the server has accepted the request into such a reasoning phase, silence is bounded by a 5-minute reasoning patience (or `remote_model_idle_timeout_secs`, if longer) since the last real progress. The phase starts on Chat Completions' first chunk when the request asked for reasoning (an effort or thinking switch, or a profile with a reasoning API) or on any streamed reasoning; on Responses at `response.created`/`response.in_progress` when the request sets a reasoning effort other than `none`, or at a reasoning output item. Answer text, refusals, tool-call arguments and non-reasoning output items return the stream to the ordinary idle limit. Some servers and gateways send nothing at all until hidden reasoning ends, so a request that asked for reasoning also waits up to the same 5 minutes (or `remote_model_idle_timeout_secs`, if longer) for its first event; other requests keep the 60-second first-event limit. Esc/Stop still ends the request within about 100 ms. Gemini and Bedrock stream visible thoughts and have no silent accepted phase, so they keep the ordinary limit.
- GitLab Duo Agent workflows use `dial_agent` as the entry point and `dial_inline_prompt` as the prompt ID. Tool actions accept bare names or the `mcp__dial__` prefix.
- GitLab Duo Agent uses the configured request timeout for WebSocket setup (including the proxy tunnel, TLS and HTTP upgrade), then starts a fresh idle limit while waiting for workflow output. New checkpoint text renews the idle limit; socket keepalives do not. `0` disables both model deadlines, not cancellation or the bounded workflow cleanup request.
- Devin accepts its validated Connect completion trailer without waiting for the server to close the HTTP body. A disconnect before the trailer still fails the request.
- Requests to `api.anthropic.com` ask for `thinking.display: "summarized"` on models marked `summarized-thinking` in the catalog, including `claude-fable-5-2`, when adaptive thinking is on and no display is set. This lets the provider stream readable summaries during thinking. Thinking is billed the same either way; proxies and other hosts are left unchanged.
- Gemini models with budget- or level-based thinking request thought summaries (`includeThoughts: true`) without overriding the provider’s default budget or level. Explicitly turning thinking off still disables summaries.
- A stall maps to an incomplete stream, which is transient. It retries under `retry.max_attempts`, and the partial reply and its tool calls are discarded before the retry.
- Native Anthropic idle errors report whether `message_start` arrived and whether a `ping` was observed since the last semantic progress. These observations describe this attempt, not the cause of a provider or network stall.
- Sockets opened by the cancellable HTTP transport and WebSocket TCP connector enable TCP keepalive probes after 30 seconds of silence (every 10 seconds, 3 probes). For WebSockets this includes the socket underneath an HTTP CONNECT tunnel. A path that dies while the model is silent (sleep/wake, a network or VPN switch, an expired NAT mapping) can fail sooner than the model idle limit and retry on a fresh connection. A live server answers probes however long the model takes, so slow replies keep the full limit. These are kernel probes, not billed requests or prompt-cache refreshes, and they do not renew model-progress deadlines. Retry notices show how long the failed attempt ran.
- Local model servers (localhost or LAN) keep an unlimited first-event wait. `worker_timeout_secs` (default `0`) still governs local workers. `0` on `remote_model_idle_timeout_secs` is an explicit opt-out.
- The agent's `request_recovery` silence watchdog is local-generation-only and applies to parent and worker requests. It does not interrupt model loading or prompt processing before generation begins. Once generation stalls, `silence_secs` cancels only that inference and `retry_once` permits one same-context retry without replaying completed tools. Remote requests use the transport's `remote_model_idle_timeout_secs` and `[retry]` policy instead, avoiding competing cancellation and retry deadlines. Loading/prefill may remain silent when an engine cannot report measured progress; user cancellation and configured transport/startup limits remain active.
- OpenAI-compatible usage reports with `completion_tokens: 0` are processing telemetry, not evidence that generation has begun. They cannot arm the local generation-silence watchdog before output; positive output counts still report generation. Token accounting is unchanged.
- The silence watchdog requires advancing telemetry (phase or token-count high-water marks), nonempty text/reasoning, or tool argument progress. Repeated status/rate reports and notices do not renew its deadline. Once generation starts, stale loading/prefill reports cannot disarm it; a provider retry resets the attempt's watchdog state.
- Some local servers (LM Studio, for example) hold a tool call's arguments until the call is complete, and for some models its name too, so a large `write` is silent by design. The watchdog's limit is raised to at least 600 seconds (a larger `silence_secs` is kept; `0` stays disabled) while a tool call is open with no arguments streamed, and after reasoning or text when the request offers tools and no call has appeared yet. The second case does not apply to servers that report output token counts, since those would keep advancing. The first streamed argument bytes restore the normal limit. A server that really hangs in one of these gaps is therefore noticed after 10 minutes; you can stop the turn sooner.
- A failed or cancelled request to a Dial-managed server stops that server and its descendants before reuse. The next request starts a fresh process rather than queueing behind abandoned inference. External servers are never killed. Non-cancellation failures include a bounded stderr tail from the failed request, preserving the original error classification.
- Local startup health checks and embedding warm-up observe cancellation, including when the startup timeout is unlimited. The supervised server's one-shot generation/embedding warm-up is distinct from optional `preparation.local_prefix` and paid hosted prompt-cache refresh.
- ChatGPT/Codex Responses requests (HTTP and websocket) send `prompt_cache_key` whenever the session has one, unless the profile sets `prompt_cache = false`. The key is derived from the session identity, account, and history generation, so it is stable within a session. API-key Responses requests to `api.openai.com` also send it unless `prompt_cache = false`, since it is only a cache-routing hint there. Other API-key Responses hosts keep the declared `capabilities.prompt_cache` gate, and all API-key routes keep the `prompt_cache` breakpoint policy.
- The Codex backend routes prompt-cache affinity by the `session_id`/`conversation_id` headers, not by `prompt_cache_key`. The websocket handshake and HTTP SSE requests both send them (the dial session id), so a websocket-to-SSE fallback keeps its cache. A cached websocket idle for more than 30 seconds is replaced before use, because the backend evicts idle sockets without a close frame. A reused socket that fails before any event (a broken-pipe write, or a close with nothing received) is replaced inline and the request replayed in full. Only a fresh socket's failure moves that session/account/model to SSE for the process.
- Codex WebSocket setup uses one elapsed timeout budget across address attempts and TLS/HTTP upgrade, rather than restarting the budget for each address or read. Handshake network I/O checks cancellation at intervals of at most 100 ms; cancellation propagates without selecting SSE. System DNS, native certificate loading, and an in-flight blocking TCP connect cannot be preempted. Their elapsed time counts against the budget, but DNS/certificate loading can exceed it; with a zero timeout, TCP connect retains the OS timeout.
- Cached Codex WebSockets bind cancellation and no-progress limits to each active request, including reads inside a partial frame. Ping/pong traffic does not renew model-progress deadlines. Request controls are detached before returning a connection to the cache, so an earlier request's cancellation cannot poison reuse.
- Codex requests (HTTP SSE, the websocket handshake and V2 compaction) share one identity: account, beta, originator, version, `x-codex-routing-hint` (`model=<slug>`, plus `;tier=<tier>` when a service tier is sent), and `x-openai-internal-codex-residency` when the access token names a data residency, so region-pinned enterprise workspaces are not refused. The backend's `x-codex-turn-state` (an SSE response header, or the websocket `response.metadata` event) is echoed on later requests of the same turn: as a header over SSE and in `client_metadata` over the websocket. A new user turn drops it.
- Responses requests with a reasoning effort other than `none` ask for `reasoning.summary: "auto"` on `api.openai.com`, Azure OpenAI hosts, and Codex models from gpt-5.4 on, so reasoning summaries stream. api.x.ai and other hosts are left unchanged, since some reject the field.
- Host-specific Responses wire: `api.abliteration.ai` and `api.sakana.ai` never return encrypted reasoning and stream long reasoning without keepalives, so Dial omits `include: ["reasoning.encrypted_content"]` and applies no idle limit there (cancellation still works). `api.meta.ai` rejects `tool_choice`, so a forced text-only handoff sends an empty tool list instead. `api.x.ai` requests carry the session's prompt-cache key as `x-grok-conv-id`.
- Grok on Responses and hosted Chat Completions receives a single object for tool parameters with
  root `oneOf` or `anyOf` alternatives. Dial flattens only the outgoing schema before the first
  request, since xAI can reject these tools without permitting a retry. Calls are still checked
  against the original action-specific rules.

### Anthropic cache-control refusal and cache warming

- Anthropic native requests mark cache breakpoints with `cache_control`. If the endpoint refuses that field (HTTP 400 whose body names `cache_control` and a rejection), Dial retries the request once with the next narrower form: first without the 1-hour TTL, then with no markers. Unrelated 400s are not treated as refusals. A refusal is remembered per endpoint (URL without query) and model for the process, so later requests start at the narrower form.
- `cache.warm` (default `off`) can keep the settled prompt prefix warm after a turn ends, so a follow-up within the cache lifetime reads the cache instead of rewriting it. Each replay is a real billed request recorded under the `cache_warm` purpose in usage and cost; it costs the cache-read price on a hit. Native Anthropic replays use the documented pre-warm form: an unstreamed request with `max_tokens: 0`, built exactly like the live request (same `thinking`, effort and tools), which generates no output. Budget thinking (`thinking.type: "enabled"`) is rejected with `max_tokens: 0`, so a replay of a budget-thinking request omits it and refreshes only the tools and system entries. A replay sent without usage accounting falls back to `max_tokens = 1`.
  - `off`: no replays.
  - `streaming`: replays only while an agent run is streaming a reply, for up to 30 minutes from the last settled prefix.
  - `idle`: also replays between runs, for up to 60 minutes from the last settled prefix.
- A replay is armed only when the economics favor it: the expected savings over the next replay must exceed $0.001 at catalog prices. All replays after one real turn buy the same single avoided miss, so warming also stops once their combined cost would exceed that expected saving. Without catalog pricing for the model, warming does not start. The successful native request supplies its effective cache lifetime, including cache-control refusal fallback: five-minute prefixes refresh after four minutes; one-hour prefixes after 59 minutes. Unknown or disabled retention disarms the previous prefix rather than guessing.
- Warming stops when the mode changes to `off`, the active route/configuration changes, the window ends, a replay wrote the cache instead of reading it, or the replay backend is unavailable. Replays are bound to the configuration of the route that actually served the request, including session switches and fallbacks, rather than the initial default model. Accepted tool-call and text-only replies both replace the armed prefix with the request that produced them, not the newly generated reply. Worker stop reports appear as notices at the start of the next turn; route changes discard the old worker. Hermetic evaluation runs never replay.
- Warming applies to native Anthropic routes only. Other providers and local servers have no equivalent cache control and never replay.
- Pending invalidations and run-end events are applied before a due replay. If the bounded event queue overflows, warming stops rather than silently losing a stop event; a later request can start a fresh worker. Dropping the session's warmer prevents new replays even if a run guard remains alive. A request already in flight may finish within its bounded replay timeout.

## Stable prompts and immutable media

System assembly separates frozen guidance, stable project/tool context, and dynamic admitted memory. Transient guidance stays at the conversation tail; history is never sorted. Custom templates are treated as dynamic because their interpolation may include changing data. Parent and worker assembly use the same band ordering. Bookkeeping fields are removed before provider serialization and training-template validation.

New image-bearing history owns verified pixels before inference. Persistent sessions store content-addressed artifact references with source-path provenance; no-session conversations retain bytes in memory. Deleting or overwriting the original file does not alter the historical image. Legacy path-only references still verify their recorded digest, fail safely when stale, and produce bounded per-conversation notices. The harness records capture failures instead of substituting newer pixels. Ordinary artifact GC recognizes the retained image references.

`Backend::wire_observation()` reports hashes and byte counts after provider transformations and image encoding, at HTTP serialization or the outgoing WebSocket request. Signed requests are measured without reserialization. Parent journals retain `provider_wire` observations. Fingerprints retain no prompt text, media, credentials or URLs; common prompt bytes are not token counts or proof of provider cache hits. Actual provider usage remains the authority for cache accounting. HTTP retries are transport attempts. A WebSocket continuation (`chained`) hashes the transmitted delta for `payload_*` but compares the full logical prompt, so an append still reads as `invalidation = none`; a prompt that held across an HTTP/WebSocket switch reads as `transport_changed`. Each accepted request's `transport`, `invalidation`, `common_prompt_bytes` and `prompt_bytes` are also stored in the stats ledger's `requests` table. A low `cache_read` with `invalidation` `none` or `transport_changed` is a provider-side miss (routing or eviction); `prompt_changed` means dial changed the prompt, and `changed_part` names the request section where it first differed (`system`, `tools`, `messages`, or the provider's equivalent such as `instructions` or `input`). A change in `system` or `tools` invalidates the whole cached prefix; a change in `messages` keeps the part before it.

The same rows also record `first_output_ms` and `effort`. `first_output_ms` is the wall time from the final attempt's dispatch to its first streamed text, reasoning or tool-argument output; retries and backoff before it are excluded. It is NULL for replies that were not streamed. `effort` is the reasoning effort the request asked for (`off` when thinking was disabled). It is NULL when no profile set one and the provider default applied. It records what was requested, not what the provider spent; `reasoning` holds reported thinking tokens when a provider reports them.

## Reading inference speed and timing

The terminal’s expanded activity row and Desktop’s live progress distinguish **prefill**
(prompt processing) from **decode** (generation, including streamed reasoning and tool arguments).
The plain-RPC `model_progress.progress.tokens_per_second` rate belongs to the current `phase`.
`rate_source` identifies the measurement:

- `native`: reported by the inference engine, preferred over samples from the same phase.
- `observed`: change in reported token counts divided by elapsed time since the first sample.
- `estimated`: the same calculation using a byte-based token estimate. Estimates are for display
  only. An exact count replaces an estimate and starts a new sampling window.

A phase change or retry resets sampling. `estimated` on the progress object describes the **count**,
not the rate. A single sample without an engine rate cannot establish a speed.

Desktop’s speed tooltip on the latest answer and the terminal’s turn stats (as space allows) show
measurements for the last request, not the entire sequence of tool calls. Plain-RPC `usage`
includes `seconds` and optional diagnostics:

- `first_output_ms`: final attempt dispatch to the first streamed output, which can be reasoning
  or tool arguments. This is not necessarily time to the first visible answer or pure prefill time.
- `load_secs`, `prefill_tokens_per_second`, `decode_tokens_per_second`: engine measurements when
  available, independent of client-side observations.
- `request_tokens_per_second`: output tokens divided by the full request `seconds`, including
  prompt processing and retries. **End-to-end** (`e2e`) speeds in aggregate usage reports likewise
  divide total output by total model request time. Neither measures decode speed alone.

### Responses WebSocket

`codex_websocket` (on by default) covers ChatGPT Codex and OpenAI API keys on `api.openai.com`.
A session keeps one connection open and sends only what is new. For API keys:

- Other Responses hosts, and requests outside a session, use HTTP.
- A socket is used only with the key and headers it was opened with. Dial keeps a hash of them, not
  the key. A rotated or replaced key opens a new socket.
- If the server lost the previous response or the socket reached its age limit, Dial opens a new
  socket and sends the full request.
- If the server refuses a request before producing anything, Dial sends it over HTTP
  (`http_fallback_rejected`), where the usual recovery applies. After a request or key refusal the
  session stays on HTTP for that model; after a rate or quota limit it does not.
- A redirect during an answer starts a new request instead of steering the running one.

Typing a message reopens a hosted connection that has expired. This opens a socket or an HTTPS
connection only; it sends no prompt and no model request.

### Responses transport diagnostics

Request stats distinguish `websocket_new`, `websocket_reused` and `websocket_new_replay`.
The `_chained` suffix means Dial sent only a delta referencing the previous response;
socket reuse alone does not imply a delta. HTTP fallback labels distinguish initial setup
(`http_fallback_setup`), a failed reconnect (`http_fallback_reconnect`), a remembered
HTTP-only route (`http_fallback_pinned`) and a stream watchdog stall (`http_fallback_stall`).
The optional wire `route` describes the final attempt alongside `transport` and `chained`.
These labels contain no prompt, response ID, socket ID or provider error text. They do not
measure server-side cache hits.

## Runtime usage attribution

The runtime usage ledger keeps independent main/worker and model breakdowns, plus `by_purpose`:
`agent` (ordinary main or delegated inference), `retrieval` (semantic source ranking),
`compaction` (foreground/background summarization, including native and remote routes), `memory`
(recall, capture and maintenance inference), `repair` (constrained or coach repair), `judgment`
(model-backed judgments), and `auxiliary` (side questions/rule generation). Purpose follows the
operation, not the configured model role: the same `small` model can rank source or compact history.
Auxiliary inference acquires a cancellable provider slot for its actual route, including requests
reusing the main backend. Classification uses nonblocking admission; compaction and routing do not
take a duplicate outer permit that could deadlock a single-slot backend.
Each breakdown partitions `all`; adding breakdowns together double-counts usage. Retries, failed
requests, cache counts and observed prices retain the request's original purpose and turn, including
late worker results. Purpose attribution does not alter shared worker budgets or permissions.

Missing provider usage and missing prices remain unknown, not zero-cost success. The ledger covers
the current runtime, not restored historical usage or an invoice. Cache/reasoning counters have their
own coverage fields and must not be interpreted as fully reported when those fields are absent.

Backends created during a fallback or cooldown return join the existing turn ledger before their
first request. Owner-rejected auxiliary replies and full-generation guidance/edit-preview retries
record discarded responses under the purpose that requested them; discarding does not erase their
physical tokens or cost. Partial batch interception is not a discarded full generation.

## Secret masking

`[secrets] enabled = true` (the default) keeps secrets out of what a hosted model sees. Each
request's messages (user text, tool results, replayed assistant text and tool-call arguments,
including strings inside nested JSON) are rewritten before wire serialization; the static system
prompt and tool definitions are not. Local (Dial-launched MLX/llama) and on-device routes never leave
the machine and are not masked.

- **Sources.** Credential-shaped tokens (the same patterns as transcript redaction, in
  `dial_core::credentials`: vendor API keys, JWTs, bearer tokens, PEM private keys, URL passwords);
  values of environment variables whose names contain `KEY`, `TOKEN`, `SECRET`, `PASSWORD`, `PASSWD`,
  `CREDENTIAL` or `AUTH` (`secrets.env`, default `true`, read at startup); and literals in
  `secrets.values` (settings.toml only). Values shorter than 8 bytes are never masked, and
  `secrets.values` rejects them.
- **Placeholder.** `$$SECRET_<12 hex>$$`, the first 6 bytes of HMAC-SHA256 of the secret under a random
  per-install key stored owner-only at `<dial home>/secret-mask.key`. The same secret always maps to
  the same placeholder, so prompt-cache prefixes stay byte-stable across turns and restarts, and the
  placeholder cannot be dictionary-tested without the key. Overlapping or duplicate secrets collapse
  to the longest span.
- **Restoration.** Placeholders the request carried are restored in the reply before anything else
  sees it: streamed text (chunk boundaries are handled), reasoning, tool-call arguments (nested JSON
  strings are restored structurally, so quotes in a secret stay valid) and native replay content. Tools
  therefore run with the real value, and the session journal stores real values. A placeholder the
  request did not contain is left untouched.
- **Failure.** If the key cannot be read or created, backend construction fails; Dial never falls back
  to sending raw text. Provider-owned opaque fields (signatures, encrypted reasoning) are not rewritten.
- Masking is best-effort pattern matching: a secret with no recognizable shape that is not in the
  environment or `secrets.values` is sent as written. Files the model reads are masked only on the way
  out; the model cannot tell you the real value, but it can still act on a placeholder you give a tool.

## Retries and image input

Devin also requires its successful completion trailer and complete framing before releasing text or tool calls. The session resolved by `GetUserJwt` is reused across requests in the process until shortly before its user JWT expires (five minutes when no expiry is readable); an authentication failure discards it so the next attempt signs in again. Connect responses from Devin and Cursor enforce expanded-byte limits as well as wire-byte limits. Cursor reuses one connection for the appends and heartbeats of a request. Endpoint API-key credentials are resolved again for each retry attempt, so replacement or removal during backoff takes effect before the next dispatch.

**Rejected reasoning parameter.** If a request fails with HTTP 400 and the body names `reasoning_effort`, `reasoning.effort`, or an unsupported parameter involving `reasoning`, Dial retries once without the reasoning parameter (including an explicit thinking-off). A retry that succeeds is remembered for that endpoint URL and model for the life of the process, so later requests omit the parameter up front. Nothing is written to configuration. An unrelated 400, or a request that sent no reasoning parameter, is not retried.

**Rejected tool schemas.** Providers accept different subsets of JSON Schema and refuse the whole request (HTTP 400/422) when a tool uses something else. When a hosted or configured endpoint's error is about a tool schema, Dial changes only the copy it sends and retries, at most four times and within `[retry].max_attempts`:

1. Remove the keywords the error names (`const` becomes a one-value `enum`).
2. Send every tool with basic types, descriptions, required fields and string choices only. Strict tool calling is off in this form.
3. Leave out the one tool the error identifies by name or index. If it identifies none, the provider's error is shown.

Each step shows a notice. The form that succeeds is saved for that endpoint URL and model in `cache/tool-schema-fits.json` under the Dial home for 30 days, without the URL or credentials; delete the file to start over. A tool left out is offered again when its schema changes. Calls are always validated against the original schema, so simpler schemas can cause a corrected call but never admit invalid arguments. Dial's own local runtime, and errors delivered inside an already started stream, do not use this retry. `/tools schema` lists the tools last sent and any adjustment; `/tools schema <name>` prints one definition exactly as sent. Clients use `session_panel` with `view: "schemas"` and an optional `tool`.

**API-key pools.** A provider can name several keys: `api_key_env` plus `api_key_envs = ["KEY_B", "KEY_C"]` on `[providers.<id>]`. When the active key is rate limited or out of quota, that key is blocked until the Retry-After or quota reset time (60 seconds when the provider gives none, at most one hour) and the same request is retried at once with the next key whose variable is set. This consumes one attempt. The key that works keeps serving later requests, and blocks are shared by every session in the process. If no other key is available the ordinary backoff applies. Pool state is process-local and never persisted; only variable names are tracked, so key values are never logged. Each variable must belong to the provider's origin, as for `api_key_env`. A pool needs a key-authenticated endpoint; OAuth and subscription routes do not use one.

Transient provider errors use fixed retry waits with server retry hints and visible notices (up to `[retry].max_attempts`
attempts, default 10; unhinted waits double from 2 seconds up to 60 seconds, every wait is bounded by `[retry].max_delay_secs`, default 300, and longer server hints stop the request). This includes macOS socket `Invalid argument (os error 22)` and
TLS `BadRecordMac` alerts before a response arrives. Each retry opens a fresh connection; TLS certificate
verification remains enabled. Disconnected or prematurely closed ChatGPT, compatible chat, and
Anthropic streams also retry within that bound, discarding the failed attempt's partial reply and tool
calls. Completed tools from earlier requests are retained. Configured native Anthropic idle timeouts
and transient streamed errors also retry; malformed events and authentication failures stop immediately. Exhausted retries pause the
turn with a reason and instructions to continue. `@image.png` and image `read` calls attach actual
PNG/JPEG/GIF/WebP pixels, downscaled to fit 5 MiB when larger (sources up to 64 MiB). Image reads work in the project and in
every directory added to the session, including read-only ones. To supply an image from anywhere else, explicitly reference its
absolute path or home path, such as `@"/Users/me/Desktop/Screenshot 1.png"` or `@~/Pictures/example.jpg`.
Pasted standalone or quoted image paths also attach automatically without `@`. The model can reread
exactly those supplied images; other external tool reads stay confined. If an image cannot be attached, both you and the model
are told which one and why. Sessions store file references and content hashes, not base64;
changed or missing attachments are skipped with a notice rather than silently replaced on replay.
Browser screenshots and non-silent desktop screenshots attach rendered pixels automatically.
On the native Anthropic Messages route, a vision-capable Claude model receives these pixels as
`image` blocks after the tool results; it does not need a separate grounding model. A silent desktop
capture returns screenshot metadata without attaching pixels. Dial's visual-work guidance calls for
proactive inspection when looking would help. Visual tasks receive an initial inspection reminder;
edits to styles/templates/components trigger a bounded completion checkpoint when no fresh rendered
pixels have reached the model. Earlier screenshots become stale after subsequent edits. If visual
inspection remains unavailable, the final result explicitly reports that it was not completed.
Known non-vision models skip images with a notice to both the user and model. Downloaded local models
with a vision encoder in `config.json` use MLX-VLM and receive the image pixels; text-only models use
MLX-LM. `dial setup` installs both runners in Dial's private runtime. The vision runner retains at most
one image-feature cache and uses process-local prefix caching: at most 256 blocks and four exact
checkpoints, within a cache-admission budget of a quarter of physical memory (the text runner's
prompt-cache share) and a 256 MiB free-memory reserve. Models with sliding-window layers, such as
Gemma 4, reuse only exact checkpoints that are a strict prefix of the next prompt. The final snapshot
includes the template's generation prompt, so reuse comes from the checkpoint MLX-VLM takes every
2,048 prompt tokens. Disk caching is
disabled, so caches cannot cross server/profile/steering restarts. The runner checks cache compatibility
before use and falls back to uncached inference when it cannot validate it. These are cache admission
bounds, not a cap on the model's total or peak memory. Vision prefill reports measured token counts
where the pinned runner exposes them, otherwise remaining in the coarse processing phase with a
compatibility warning. External endpoints with unknown capabilities are attempted and may be rejected
by the provider; use a vision-capable model for visual work.

## Model profiles, prompt caching and request headers

Profiles declare capabilities for an **exact** provider/model; reasoning, sampling and vision behavior come only from that profile, never from model-name heuristics. Context windows resolve from an explicit profile or operator cap, provider catalog metadata, documented Anthropic model limits, or otherwise a local/cloud default chosen by provider host. Select with `--profile name` or `/profile name`; `/reasoning <level>`
and `/thinking on|off` update the selected profile and reject unsupported combinations.

```toml
provider = "openai"
model = "operator-model"
model_profile = "main"
[endpoint]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
[model_profiles.main]
provider = "openai"
model = "operator-model"            # replace with the exact supported model identifier
max_tokens = 8192
edit_mode = "replace"
reasoning_effort = "low"
[model_profiles.main.capabilities]  # declare only capabilities documented for that exact model
tools = true
reasoning = "openai-effort"
reasoning_efforts = ["low"]
output_limit = "max-completion-tokens"
```

For Baseten Chat Completions models that support Max (such as `deepseek-ai/DeepSeek-V4.1-Flash-1017`),
use `provider = "baseten"` and include `"max"` in the exact model profile's `reasoning_efforts`.

#### Local tool formats

Leave **Tool call format** unset when the server handles structured tools. This is the default for every model. If a tool-trained checkpoint instead emits calls as text, choose its format in model settings, or set it on the exact `[model_profiles.NAME]` table:

```toml
tool_dialect = "mistral"  # example for a checkpoint that emits [TOOL_CALLS]
```

The setting belongs to a profile whose `provider` is one of the built-in local Chat Completions ids: `mlx`, `lm-studio`, `mlx-serve`, `llama-cpp`, `docker-model-runner`, `osaurus`, `koboldcpp`, `xinference` or `muse-inference`. Model settings show **Tool call format** only for those. A profile is checked by its provider id alone, so `ollama`, `apple`, every hosted id and any custom `[providers.<id>]` name are refused when the configuration loads (`tool_dialect requires a built-in local Chat Completions provider`), even when the custom entry points at a private address. A server of a listed kind that runs elsewhere on a private network is selected under its own id through that id's base-URL variable (see [providers and discovery](provider-catalog.md#providers-and-discovery)). At send time the resolved URL must still be loopback or private.

| Setting | What a tool call looks like |
|---|---|
| `qwen3` | Hermes JSON object in `<tool_call>` (also used by Qwen2.5) |
| `qwen3-coder` | Nested `<function=…>` and `<parameter=…>` tags |
| `mistral` | `[TOOL_CALLS]` followed by call data |
| `llama-json` | `<\|python_tag\|>` followed by a named JSON call |
| `deep-seek`, `kimi` | The corresponding model's explicit call/argument/end tokens |
| `inkling`, `harmony` | Addressed Inkling JSON frames or Harmony commentary function calls |
| `glm` | `<tool_call>` with `<arg_key>` and `<arg_value>` parameters; a parameter declared as a string keeps an unquoted value exactly as written |
| `pythonic` | A literal list such as `[read(path="a.rs")]`; never evaluated as code. Function and argument names may contain dashes and dots after the first character |
| `fenced-json` | A fenced JSON object with `name` and `arguments` |

Select by the checkpoint's **output syntax**, not its filename or vendor. Dial sends the function definitions as text, encodes prior assistant calls in the selected syntax, and groups tool results into user turns marked with `<tool_response>`. These are Chat Completions messages, not replacements for the checkpoint's tokenizer or chat template. Saved history is not rewritten. Training capture uses the same projection or skips a request it cannot reproduce. Tool-free calls do not gain tools. Prose, truncated frames, reasoning and calls to unoffered functions are not executable in this mode. Recovered calls still pass through schema validation and the usual approval policy. Reset the setting to return to native handling. Hosted routes, native Ollama chat and strict native tool generation do not use these text codecs.

To try tool handoffs **from thinking**, set `thinking_tool_calls = true` on the exact `[model_profiles.NAME]` table of a local Chat Completions model (including a private `endpoint` profile). Leave `tool_dialect` unset. This is off by default and cannot be combined with strict native tools. It works only when the server exposes thinking through its reasoning field or `<think>` markup.

When a tool can answer a question that would change the model's next step, Dial asks it to emit a standalone `@tool {"name":"…","arguments":{…}}` line at that point in its thinking. The line need not be last. After a normal response end, Dial honors the first valid handoff to an offered tool, discards subsequent thinking from history, and suppresses the speculative answer. Answer text on this route is buffered until Dial knows whether there was a handoff. Truncated replies do not run, and native calls take precedence. The handoff uses the recovered-text approval policy, including per-call approval outside YOLO mode. The model receives the tool result on the next request in the same Dial turn, not in the original generation.

A recovered call is lifted only when the selected format can write it back into the conversation; one it cannot spell again stays as text, so a single unusual reply cannot fail every later request. A request that offers `pythonic` a tool or top-level parameter name outside its grammar (a leading digit, a space, a `$`) is refused with an error naming it, rather than advertising a function the model could not call.

When replaying parallel calls, Dial matches results by call ID before dropping the native fields. It refuses incomplete or ambiguous batches rather than attributing one tool’s output to another. A reply that holds more calls than a one-call request asked for is not an error: every call is lifted and the [one-call rule](async-execution.md#reply-result-budget-and-one-call-batches) decides which of them run, as it does for native calls. The provider tests exercise all eleven formats with hand-written frames. To check a particular checkpoint against `llama-server`, set `DIAL_TEST_GGUF` to its local file and `DIAL_TEST_TOOL_DIALECT` to its format, then run `cargo test -p dial-llm --lib live_tool_dialect_result_round_trip -- --ignored`.

**Runtime settings are independent of syntax.** With model sampling enabled, Dial reads managed checkpoint defaults rather than assigning sampling presets by family. Along with temperature, top-p, top-k and min-p, it recognizes `repetition_penalty` in `generation_config.json` and `general.sampling.penalty_repeat` in GGUF. The two sources are not merged value by value: a `generation_config.json` that sets any of temperature, top-p, top-k or min-p is used on its own, and the GGUF header is then ignored. Only a config that sets nothing but `repetition_penalty` keeps the header's sampler values, with the config's penalty replacing the header's. Explicit settings win: a temperature set by the harness or the profile, or adaptive sampling, keeps the checkpoint's sampler values and its shipped repetition penalty off the wire. Selecting a tool format does not resize the context, enable thinking, install a draft model or change an external server's launch flags.

Format references: [Qwen function calling](https://qwen.readthedocs.io/en/latest/framework/function_call.html), [Qwen3-Coder's template](https://huggingface.co/Qwen/Qwen3-Coder-30B-A3B-Instruct/blob/main/chat_template.jinja) and [sampling settings](https://huggingface.co/Qwen/Qwen3-Coder-30B-A3B-Instruct/blob/main/generation_config.json), [Mistral tokenizers](https://mistralai.github.io/mistral-common/usage/tokenizers/), and [OpenAI Harmony](https://developers.openai.com/cookbook/articles/openai-harmony).

Unprofiled chat-completions requests to `api.openai.com` for a model the catalog records as an
effort-based reasoning model send the output allowance as `max_completion_tokens`, since OpenAI
documents `max_tokens` as deprecated and incompatible with its reasoning models. Other hosts keep
`max_tokens`.

Native Anthropic profiles support declared budget/adaptive thinking and `output_config.effort`.
Where the exact model's catalog record documents a request rule, the Messages body follows it:
`no-sampling` models never receive `temperature`, `top_p` or `top_k`; thinking off becomes no
`thinking` with `low` effort (unless an effort is set) on `thinking-always-on` models,
`{type: "between_tools"}` on `thinking-off-between-tools` models, and stays `{type: "disabled"}` with
effort capped at `high` on `thinking-off-up-to-high` models. Models without a record keep the
generic request.
Native Anthropic Messages requests automatically cache the stable tool/system prefix and rolling
conversation history (at most four breakpoints: the last tool, the system prefix, and two rolling
history anchors). `system` is sent as one block per prompt band (frozen, stable, dynamic) and the
system breakpoint sits at the end of the last frozen or stable band, so a change to per-turn notes
or memory in the dynamic band no longer invalidates the cached tools and stable system prompt.
Subscription requests keep their billing and Claude Code identity blocks first. A prompt with a
single cacheable band is still sent as one plain string. Native compaction requests carry the same
breakpoints, so summarizing a long history reads the cached prefix. A live-prefix Soft or Handoff
summary on Anthropic Messages (`Backend::live_summary_profile`) resends the live request's wire
messages unchanged with one transient instruction after them and keeps the live `tool_choice`, so
both rolling breakpoints land where the live turn put them; forcing `tool_choice: none` there would
invalidate the cached messages. Request-local task packets and
reliability guidance stay outside the reusable prefix. After a tool exchange the rolling markers
target the latest stable result and the previous user-side boundary, not the intervening assistant
call. Signed thinking blocks are never cache anchors. Tool schemas are ordered deterministically,
and changing harness guidance no longer rewrites tool descriptions.

### Cache-stable tool surfaces

Editing `tools` between requests invalidates every cached prefix after it, so on two verified
routes the main loop sends one tool surface and changes only which tools are callable
(`llm::tool_offer`, `Backend::tool_exposure`). Dial's admission remains the authority: a call to a
tool the request does not offer is refused before schema validation, approval or execution, and
loading still grants no permission.

- **Anthropic Messages on `api.anthropic.com`** (API key or subscription), with no proxy body hook,
  for Claude 4.5 or later. New releases need no Dial update; only the older generations are
  excluded by name. The stable core is sent loaded. Compact unattended runs omit unused
  specialists until offered or referenced by a retained load result; a load can change the
  tool prefix. Other catalog runs also declare unused eligible tools with `defer_loading: true`.
  A successful `tool_load` (or `tool_search` with `load`) whose names all qualify returns
  `tool_reference` blocks in its `tool_result`, which the API expands. Keeping a stable
  catalog did not prevent re-caching: on 2026-12-29, with a Claude Sonnet 5.6
  subscription, the request after each new `tool_reference` read none of the conversation from cache
  and later requests read all of it again. Declaring an extra placeholder deferred tool from the first
  request, or keeping the loaded tool's definition identical, made no difference. Loading everything
  needed in one call therefore costs one miss instead of several. Deferred tools sort after the
  loaded ones and the tool cache
  marker sits on the last loaded tool (deferred tools cannot carry `cache_control`). A partial load,
  an unload, or a load with a known readiness blocker keeps its text result; an offered tool with
  no kept reference (a controller load, a mode tool, a compacted result) is sent loaded. Planning-
  gate and single-call narrowing keep the surface and are refused by state. A 400 naming
  `defer_loading` or `tool_reference` resends the plain callable set once and latches that
  endpoint and model to it for the process. No beta header is sent: the feature is documented as
  stable.
- **OpenAI Responses on `api.openai.com`** (API key, not ChatGPT/Codex): the full offer plus
  `exit_plan` and `goal` is sent, and a request that offers fewer of them adds
  `tool_choice: {"type":"allowed_tools","mode":"auto","tools":[...]}`. Handoff's forced `none`
  wins. Loads still add schemas, as before.
- **Every other route**, subagents and hermetic runs receive exactly the callable set and plain
  tool-result text, as before. Recorded tool contracts are always checked against the callable
  set, so resumed sessions validate as they did.
A reply that ends with Anthropic `stop_reason: "refusal"` or `"pause_turn"` keeps that finish reason;
`Reply::provider_stop()` reports it as a refusal (with the `stop_details.category` label when the
API sends one) or a paused server-tool turn, so neither is mistaken for a finished answer.

In an Anthropic model profile, `prompt_cache=false` opts out (use this for a compatible endpoint
that does not support caching). Omission enables automatic caching; existing `prompt_cache=true`
still requires `capabilities.prompt_cache=true`. `cache_retention="auto"` (default) uses one-hour
retention for OAuth requests to the official Anthropic API, five-minute retention otherwise.
Set `cache_retention="short"` to force five minutes or `"long"` to request one hour from an endpoint
that supports it. One-hour retention applies to the tool and system breakpoints only; the rolling
history breakpoints always use the five-minute default, which keeps every longer-lived entry ahead
of the shorter ones and avoids paying the one-hour write price on every turn's new history. Long-lived cache writes can cost more for API keys; retention does not reduce
generated reasoning/output tokens, and Claude subscription quota savings must be measured separately.

Endpoint/model selections can declare `protocol = "chat-completions"`, `"responses"`, `"anthropic"`, `"gemini"` or `"ollama"`, or another of the recognized wire protocols (`bedrock`, `vertex`, `vertex-anthropic`, `azure-responses`, `copilot`, `gitlab-duo`, `gitlab-duo-agent`, `factory-droid`, `devin-agent`). No provider-name guess converts a custom endpoint into a different wire
format. Native encrypted/signed history stays scoped to its real provider/model/endpoint/account;
changing that identity requires a clean or safely reconstructed portable view.

`azure-responses` accepts a base URL of the resource (`https://<resource>.openai.azure.com`), its
`/openai` path or its `/openai/v1` path; each resolves to `/openai/v1/responses`. When the
endpoint has no base URL, `AZURE_OPENAI_BASE_URL` and then `AZURE_OPENAI_RESOURCE_NAME` supply
it; when it has no credential (and no `api-key` or `Authorization` header), `AZURE_OPENAI_API_KEY`
is sent as `api-key`. `AZURE_OPENAI_API_VERSION` sets `api-version` (default `v1`).

Custom request headers are ordered rows, inherited when omitted or `"inherit"`, and explicitly
cleared by `[]`. The model-route settings editor exposes them with F8. Literal values are explicitly
nonsecret; secret values must reference environment-variable names:

```toml
[endpoint]
headers = [
  { name = "X-Client", value = { literal = "dial" } },
  { name = "X-Proxy-Token", value = { env = "DIAL_PROXY_TOKEN" } },
]
```

At most 32 headers are allowed. Authentication, account/tenant routing and transport-owned names
cannot be overridden. Missing/invalid environment values fail closed without echoing secrets.
An explicitly empty credential environment variable clears a lower-precedence saved key.
ChatGPT account IDs and role accounts are pinned by the owning session and constrained by private
global account policy; project settings cannot silently rotate accounts or widen that policy.

Providers may automatically reuse prompt prefixes. Responses sends a session/account/route-scoped
cache key only when the exact profile declares support and does not opt out. Cached read/write usage
is reported separately; unknown counts/prices remain unknown. Output-limit recovery honors its
increased request budget.
Completion is the model's call: Dial does not add a review round after edits or shell commands.
When a turn ends, changed files are listed for the user. Approval, todo, and configured focused
verification gates remain.

### Provider-specific routing and explicit caching

These settings extend the existing `model_profiles` contract: select the provider/model normally,
and use an exact matching profile (`--profile name`, `/profile name`, or `model_profile` in TOML)
when opting into these controls. A unique exact-model profile is also resolved automatically.
No extra agent tool calls or provider-owned agent loops are introduced. Dial still executes tools
and enforces approvals, history and cancellation.

**OpenRouter.** Only the `openrouter` provider with Chat Completions or Responses accepts
`openrouter_routing`. Omitting it leaves OpenRouter/account defaults unchanged:

```toml
provider = "openrouter"
model = "anthropic/claude-sonnet-4.5" # replace with your chosen exact OpenRouter model
model_profile = "private"

[model_profiles.private]
provider = "openrouter"
model = "anthropic/claude-sonnet-4.5"

[model_profiles.private.openrouter_routing]
sort = "latency"                   # price | latency | throughput
only = ["anthropic"]               # hard provider allowlist; use current upstream slugs
allow_fallbacks = false
require_parameters = true
data_collection = "deny"           # allow | deny
zdr = true

[model_profiles.private.openrouter_routing.max_price]
prompt = 3.0                       # USD per million input tokens
completion = 15.0                  # USD per million output tokens
```

Optional `order` prefers provider slugs in order; `ignore` excludes slugs. Optional `max_price.request`
and `.image` are USD per unit. Unknown fields, malformed/empty slug lists and nonfinite/negative prices
are rejected. Preferences, including explicit `false`, remain on each retry; they are never stripped
to recover a failed request. An active routing profile disables Dial's automatic model fallback and
compaction promotion, because those exact-model constraints cannot safely transfer to another route.
An explicit user model selection remains available. OpenRouter enforces upstream eligibility;
`zdr` is not an unconditional no-retention guarantee (account safety-retention policies still apply).
See [OpenRouter routing](https://openrouter.ai/docs/guides/routing/provider-selection).

**Gemini explicit caches.** Implicit caching is unchanged. Explicit caching is **off by default**;
it creates billed server-side storage and may cost more for short or infrequently reused prompts.
Enable it only for a suitable exact native-Gemini model profile, after checking current cache prices:

```toml
provider = "gemini"
model = "gemini-2.5-pro"
model_profile = "cached"

[model_profiles.cached]
provider = "gemini"
model = "gemini-2.5-pro"

[model_profiles.cached.gemini_cache]
ttl_secs = 300
min_tokens = 4096
max_entries = 4
max_prefix_bytes = 1048576
```

Supported identifiers are `gemini-2.5-pro`, `gemini-2.5-flash`, `gemini-2.5-flash-lite`,
`gemini-3-pro-preview`, `gemini-3-flash-preview` and `gemini-3.1-pro-preview` (also with `models/`).
Unknown/custom and Gemini 4+ identifiers bypass explicit caching. This conservative allowlist is not
a promise that a retired model is still available. Native Gemini protocol is required; use
`gemini_cache`, not generic `prompt_cache` or `cache_retention` overrides. Vertex AI hosts
(`aiplatform.googleapis.com`) keep their resources under different paths, so `gemini_cache` is
ignored for `protocol = "vertex"` and those requests use ordinary inference.

Dial first observes a prefix without creating storage. A repeated stable prefix is admitted only
after an automatic `countTokens` request confirms at least `max(min_tokens, 4096)` tokens. The
prefix contains stable instructions/tool policy and eligible immutable first-user text when followed
by later conversation; current tails, model thoughts, tool results and media are not frozen.
Changing instructions, tools, endpoint, credentials or model isolates the cache. Cache preparation
adds backend HTTP requests, not model-visible tool calls. A failed `countTokens` or create request is
treated as a cache miss: the turn continues uncached (cancellation still stops it), and the
tombstone below keeps the failed prefix from being retried immediately.

TTL must be 30–3600 seconds, `min_tokens` 2048–1048576, `max_entries` 1–32, and the byte bound
1024–4194304. There are at most 32 process-local slots globally, also bounded per endpoint/auth/model
scope. Busy/full/small or nearly expired entries use ordinary inference. Successful resources remain
reusable until TTL, without renewal; local state is not persisted. Failure/cancellation deletes a
known resource with an independent two-second best-effort cleanup budget and no detached task.
Unknown create outcomes, failed deletion and process exit rely on the requested server TTL; storage
may remain billed until expiry. A tombstone prevents immediate recreation after an ambiguous create.
Cache rejection surfaces the original generation error, not an uncached replay. Cached token usage
continues through the normal usage parser; the usage ledger is not a full storage-charge invoice.
See the [Gemini cache API](https://ai.google.dev/api/caching) and current provider pricing before
opting in. No cache-hit, latency or cost improvement is guaranteed.

### Google Vertex AI

`protocol = "vertex"` sends Gemini GenerateContent to Vertex AI and `protocol = "vertex-anthropic"`
sends Claude Messages (`:streamRawPredict` when streaming, `:rawPredict` otherwise). Configure an
endpoint/model selection with one of these protocols:

- **Location.** A regional `base_url` such as `https://us-east5-aiplatform.googleapis.com` selects
  that region; `https://aiplatform.googleapis.com` always uses `locations/global`; the multi-region
  hosts `https://aiplatform.us.rep.googleapis.com` and `https://aiplatform.eu.rep.googleapis.com`
  use `locations/us` and `locations/eu`. Without a Vertex `base_url`, Dial reads
  `GOOGLE_VERTEX_LOCATION`, `GOOGLE_CLOUD_LOCATION`, `VERTEX_LOCATION` or `CLOUDSDK_COMPUTE_REGION`
  (`global` selects the global host, `us`/`eu` the multi-region host) and defaults to `us-central1`.
  See [Vertex AI locations](https://docs.cloud.google.com/gemini-enterprise-agent-platform/resources/locations).
- **Project.** An OAuth grant's project, else `GOOGLE_CLOUD_PROJECT`, `GCP_PROJECT`,
  `GCLOUD_PROJECT`, then the ADC file's `project_id`.
- **Credentials.** A configured access token is sent as `Authorization: Bearer`. Without one, Dial
  uses `GOOGLE_CLOUD_ACCESS_TOKEN`/`CLOUDSDK_AUTH_ACCESS_TOKEN`/`GOOGLE_OAUTH_ACCESS_TOKEN`, then
  Application Default Credentials (`GOOGLE_APPLICATION_CREDENTIALS`, `CLOUDSDK_CONFIG`, the gcloud
  default file: service-account, authorized-user and impersonated credentials), then the GCE
  metadata server. `GOOGLE_CLOUD_QUOTA_PROJECT` or the ADC `quota_project_id` sets
  `x-goog-user-project`.
- **Express mode.** A configured Google API key uses Vertex AI express mode: `x-goog-api-key` on
  the project-less `…/v1/publishers/google/models/…` path of the global host
  `aiplatform.googleapis.com`, whatever Vertex host is configured
  ([express mode API reference](https://docs.cloud.google.com/gemini-enterprise-agent-platform/reference/express-mode/api-reference)).
  Google documents no key format, so Dial recognises express keys by prefix (`AIza…` or `AQ.…`);
  any other credential is sent as an OAuth bearer. Express mode serves Gemini only;
  `vertex-anthropic` refuses an API key with an error.
- **Priority tier.** `service_tier = "priority"` on a `google-vertex` selection is sent as the
  `X-Vertex-AI-LLM-Shared-Request-Type: priority` header; Vertex has no body `serviceTier`.
  [Priority PayGo](https://docs.cloud.google.com/gemini-enterprise-agent-platform/models/priority-paygo)
  is supported on the `global`, `us` and `eu` endpoints only (some models not on all three), so the
  default `us-central1` location gets no priority; set a global or multi-region `base_url` or
  location. Projects with Provisioned Throughput use that quota first.

Native Gemini history (thought signatures, function calls) is owned by the Vertex URL (project,
location, model) and the credential source rather than the access token, so it keeps replaying
after an ADC/OAuth token refresh. See the
[Vertex AI express mode](https://cloud.google.com/vertex-ai/generative-ai/docs/start/express-mode/overview)
documentation.

### Amazon Bedrock

`protocol = "bedrock"` streams the Converse API (`/model/{model}/converse-stream`). Configure an
endpoint/model selection with this protocol and a `base_url` such as
`https://bedrock-runtime.us-east-1.amazonaws.com`:

- **Region.** An AWS `bedrock-runtime` (or `-fips`) host names the signing region; a model ARN
  (`arn:aws:bedrock:<region>:…`) must then name the same region, or the request is refused before it
  is sent. A gateway host uses the ARN's region, else `AWS_REGION`/`AWS_DEFAULT_REGION`, else the
  home region of a geo inference profile (`us.` → `us-east-1`, `us-gov.` → `us-gov-west-1`,
  `eu.` → `eu-west-1`, `apac.` → `ap-southeast-1`, `au.` → `ap-southeast-2`, `jp.` →
  `ap-northeast-1`). `global.` and bare ids on a gateway need `AWS_REGION`.
- **Credentials.** A configured API key is sent as `Authorization: Bearer`. Without one, Dial uses
  a Bedrock API key from `AWS_BEARER_TOKEN_BEDROCK`, then the AWS SDK credential chain (environment,
  profiles, SSO, process, web identity, container and instance metadata) with SigV4 signing.
  SigV4 requires the `aws` build feature; bearer tokens work in every build.
- **Thinking and effort.** Claude models think by default as on the native Messages API; adaptive
  thinking asks for `display: "summarized"` on models that omit thinking text otherwise. An effort
  goes in `output_config.effort` for Claude and `reasoning.effort` for effort-mode (OpenAI-schema)
  models.
- **Tools.** Bedrock rejects tool history without a `toolConfig`, so a turn that offers no tools
  (such as `/btw`) but replays tool calls sends a placeholder tool that the model is told not to
  call; any call to it is dropped and the turn ends as a normal stop. Images in tool results stay
  nested in `toolResult` for Claude and move into the same user message after the results for
  other models.
- **Prompt cache.** With prompt caching on, `cachePoint` checkpoints follow the system prompt and
  the last user message. `cache_retention = "long"` adds `ttl: "1h"` only on models that accept it
  (Claude 4.5 and later); others get the default five-minute checkpoint.
- **Stops.** `model_context_window_exceeded` reports a length stop; `guardrail_intervened` and
  `content_filtered` report a provider decline whose category is the stop reason.

See the [Converse API](https://docs.aws.amazon.com/bedrock/latest/APIReference/API_runtime_ConverseStream.html)
and [prompt caching](https://docs.aws.amazon.com/bedrock/latest/userguide/prompt-caching.html)
documentation.
