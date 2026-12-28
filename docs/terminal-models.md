# Models and roles

Keep model selection, roles, favorites, downloads and per-model tuning together in the Models panel.

[Terminal overview](terminal-interface.md) · [Documentation index](README.md)

- In `/models`, highlight a model and press `Ctrl+F` to favorite or unfavorite it.
  The **Favorites** view lists saved favorites; `*` marks favorites that are not the current main model.
  Favorites use the picker's global/project scope (`Ctrl-B`) and persist across restarts.
  In All models, favorites are pinned below the current main model and above other models.
  The five most recently used models that are ready to chat come next, marked **recent** in the details.
  Press `F8`, `Option+]` on macOS or `Alt+]` elsewhere (remappable as `app.model.favoriteNext`), or use `/model next` to cycle through
  available chat favorites without opening the picker. Unavailable/embedding models are skipped;
  a switch requested during a turn saves immediately and is adopted when the turn finishes rather than interrupting it.
  On the first press, if discovery is needed, the switch is retained and applies when ready.
  Escape or `/model cancel` cancels that pending switch. Changes to the selected model, saved
  favorites, scope, or discovery request also cancel it rather than applying a stale choice.
- Model and provider headers say **Save to: All projects** or **Save to: This project**. `Ctrl+B` switches the destination; compact captions keep the active destination instead of combining a global label with a project name.
- `Shift+F8` edits a model's HTTP headers for the role being picked (`Roles`, then `Enter`, then `Shift+F8`). The editor title names the model and role, and saving assigns only that role. Outside a role pick, `Shift+F8` asks you to choose a role first, so browsing never reassigns main. Inside the editor, `F9` inherits the provider's headers (`Tab` only moves between fields, so it works on legacy terminals). Below 56 columns the groups column is hidden and cannot take focus. The unmodified `F8` still works here when the global next-favorite action is not bound to it.
- Model lists in `/models` filter and sort without leaving the list. `Shift+F2` cycles the **show** filter (any, available, loaded, local, cloud, tools, vision, reasoning, priced, used) on top of the kind tabs and search; `Shift+F3` cycles the **sort** (default ranking, name, cheapest, fastest, largest context, most used; unknown values sort last). A non-default filter or sort is shown next to the kind tabs, and `Esc` clears the search first, then resets filter and sort, then closes. Unmodified `F2`/`F3` still work here when no global action claims them; some terminals do not report Shift+function keys.
- Each model row shows its context window, then on wide panes the median recorded speed (`t/s`) and the price as `$input/$output` per 1M tokens (`free` for zero-priced models). The provider-reported price comes first. A cloud model whose listing reports none shows the bundled published list price, marked with `~` (for example `~$3/$15`) and labelled "list price (estimate, not reported by the provider)" in its details. The **priced** filter and the cheapest sort include these estimates. Local endpoints never get a list price. The detail lines add max output tokens, local or cloud, the roles using the model, and a numbers line: price per 1M tokens (input, output, and cache read and write when known), the speed median with its sample count and trend, average cost per priced request, request count, average latency, error rate and total recorded cost. Usage comes from the stats database (`dial stats`), read when `/models` opens and again on `F5`. Unknown values show as `-`. Apart from the marked list prices, nothing is estimated. Requests are recorded under the backend's model id, so local checkpoints served by Dial's own engine share one label and show `-` per model.
- Selected-model details wrap across the panel width. `Tab` cycles list → groups → details → list; narrow panels skip groups, so one `Tab` focuses details. With details focused, use plain `Up`/`Down`, `PageUp`/`PageDown`, or `Home`/`End` to read assignment/save consequences, capabilities and pricing without changing the selected model. `Esc` or `Tab` returns to the list without assigning anything; Enter does not assign while details have focus. The displayed function-key shortcut also toggles detail focus: normally `Shift+F12`, or plain `F12` if it is not claimed by the global Work action or a user binding. If both chords are claimed, the Tab route remains available. `Ctrl+Up`/`Ctrl+Down` still scroll details directly, but some terminals intercept these chords; prefer Tab and plain navigation there. The list prioritizes model names: uniform availability and mostly empty LoRA columns are omitted; their selected-model values remain in the details.
- `Ctrl+D` on a downloaded local model opens a deletion review, not an immediate deletion. The review wraps the model identity, source, folder and irreversible-deletion warning. `Up`/`Down`, `PageUp`/`PageDown` and `Home`/`End` scroll without changing the selected model; the delete/keep footer stays below the review. `Enter` or `y` deletes through the download manager; `Esc` or `n` keeps the model. An unusably small review must be enlarged before it can confirm.
- **Memory** is the group after Favorites in `/models` (`/model memory` opens it directly). It lists the chat models that can serve the `memory` role, leads with the one assigned, and its header shows the active memory backend and what the `memory` role is set to. Enter assigns the highlighted model to `memory`; `Ctrl+G` opens Get models on its Memory shelf. Picking the `memory` role from Roles also lands here.
- **Images** lists discovered image-generation models, including compatible checkpoints already downloaded for MLX serve. Enter assigns an image model to the `image` role rather than replacing main. Choose the role from **Roles**, or use `Ctrl+A` on a compatible model. When unassigned the image role displays **follows main**; a vision-input model is not automatically an image generator. **Get models → Images** browses Hugging Face MLX text-to-image repositories; searching reads metadata only, and Enter explicitly downloads a chosen result with the normal cancellation controls. Downloaded image models are kept out of chat and embedding role choices.
- **Decision** in Roles selects one typed-judgment engine: a chat model, TypeSafe or local `omni/d1-omni-2b`. For Omni, run `llama-server` separately (no Python required), then select the role. See [Unified decision role](model-routing.md#unified-decision-role). Planner, judge, grounding and image-embedding assignments are no longer separate roles. Vision worker models remain configurable under `vision.grounding` and `vision.image_embedding`.
  Saved `/modelpreset` bundles retain these vision selections separately;
  older bundles are migrated before they are applied.
- **Thinking level per role.** Picking a model for a role (Roles → `Enter`, or `Ctrl+A` on a model) asks for its thinking level right away: **default** (the model's own), then the levels the catalog documents for that model, and **auto** for the Conversation model. `Esc` keeps the role unchanged. A model without documented levels is assigned directly at its default. Assigning a new model never carries over the previous model's level. On a Roles row, `t` changes only the level of the model already assigned. The level is shown in brackets next to the model name, for example `anthropic/claude-haiku-5-5 (low) · assigned`.
- **Presets** are listed in the Roles tab, below the roles. A preset saves every role's model and thinking level (Conversation included) and the vision selections. `● in use` marks the preset that matches the current roles. Enter on **Presets** (or `n` on any preset row) names a new preset from the current roles. On a preset row, `Enter` applies it, `e` replaces its models with the current roles, `r` renames it and `x` deletes it after a `y` confirmation. Names start with a letter, followed by letters, digits, `-` or `_`. Presets are saved for all projects; one defined in the project config file is changed there. The same actions are available as commands: `/modelpreset list`, `new <name>`, `update <name>`, `rename <old> <new>`, `delete <name>`, `preview <name>` and `apply <name>` (`apply` reviews every write and asks before saving; `save` and `switch` remain as older spellings).
- **Get models** follows Images in `/models` (`/model local` and `/models local` open it directly). Its **MLX**, **GGUF**, **Memory**, **Images**, **Embeddings** and **Curated** shelves switch with `Tab` or `Right`; `Left` returns to groups. Suggestions precede installed models. Type a query and press Enter to search Hugging Face; Enter on a result lists its files and explicitly downloads it in the background (GGUF asks which quantization first). Installed chat models assign main, or `memory` on the Memory shelf. Images downloads go to the Hugging Face cache and require a compatible image server/pack; they do not run through Dial's chat runner. Serve/import them, then F5 rescan and choose their endpoint in Images. The Embeddings shelf browses Hugging Face embedders; Curated lists discovered embedding endpoints and curated Ollama setup choices. Esc in Get models content explicitly cancels a running download first. Downloads keep running while browsing other groups or closing Models from groups, and remain inspectable through Activity → Downloads. Ending the session releases the manager and requests cancellation. Downloading never assigns a role; cancelling a pending role preparation keeps the old selection. See [model-downloads.md](model-downloads.md) and [model-embeddings.md](model-embeddings.md).
  Opening `/models` loads no model, starts no Python or MLX process and makes no network call; the installed list is read when it opens. Search, listing and downloads run only after an explicit key press, in the background. Switching to the Embedding shelf reads Ollama's model list from localhost. The same installed data is printed by `dial models status` (`--json` for the machine-readable form, with identical field names). On short panels the details give way to rows, and the list always keeps at least one row.
  - **Speed** is labelled end-to-end: output tokens per second of request wall time from the recorded stats, the same measure as
    `dial stats`. It uses the newest 40 successful requests with output and timing: a median, the median of the
    newest 20, and a trend (`up` or `down` when that median moves more than 10% from the 20 before them, else
    `flat`). It includes prompt processing time, so it is not a pure decode rate.
  - **Fit** reuses the `dial models recommend` estimate (configured or default 32768-token context, detected
    memory), with the layout from `config.json` for MLX and from the file header for GGUF.
  - **Version, adapter, gate** come from the learning store for that model under the current project's state
    directory, read with SELECT statements only. When several use cases share a model, the store changed most
    recently is shown.
  - **Waiting** lists the recorded blockers from the same rules as `/improve status`: verified turns since the
    last cycle against `[improve] lora_min_examples`, new turns against `min_new_turns`, and the remaining cooldown.
    Background-only gates (idle, AC power, `/compute` pause) are not read here, so an empty list means no recorded
    blocker, not that a cycle will start.
  - Anything unavailable is shown as `unknown` (JSON `null`): no stats database, no matching learning store, an
    unreadable store, or no memory reading. It is never estimated from a neighbouring value.

Use `/model backups` for guided fallback setup without editing TOML: filter cached/configured
chat choices, append backups, reorder them, choose failure triggers and cooldown/manual return,
then review the effective winning chain and data/cost warning before explicitly saving.
Global and Project scopes retain ordinary precedence. Browsing and saving do not contact any
provider or download models. See [guided backup models](model-routing.md#guided-backup-models).

`/model settings` (alias `/model-settings`; also `Shift+F7` in `/model`, or `F7` once the latest-worker shortcut no longer uses it) tunes the **current main model**.
Settings are grouped into sections, with a description and the accepted range for the selected row.
PageUp/PageDown move by the visible list height; Tab jumps to the next section, including local
setting suggestions, then wraps to the first section. Shift+Tab moves back through field sections.
`↑/↓` move, `←/→` cycle a choice or toggle and step a number (the first press starts from a sensible
value), `Enter` types an exact value, `r` resets a row to its default, `s` switches between project and
global storage, `d` opens shared context defaults, and `g` opens all shared settings. Changes validate against the model's declared
capabilities and save immediately, applying on the next request; a dot marks values you changed.
**Added instructions** (`system_instructions`) are extra system text for that model, placed after Dial's
prompt and the project's instructions. **Stop strings** (`local_sampling.stop`, up to 16) end a local
model's reply when it writes one of them; models served by MLX-VLM ignore them, and the row says so.
Profiles match an exact provider/model pair, so switching models never reuses another model's overrides.
The **Context size** row sets a per-profile token cap (2,048–2,097,152), taking precedence over shared
context settings while still respecting model/server capacity. Reset it with `r` to follow shared
settings again. This controls history and compaction, not an external server's loaded context size.
Use `/model defaults` to open **Local context default** and **Cloud context default** directly.
This shortcut starts in global scope so the defaults persist across projects and model changes;
switch scope to set a project-only default instead. Enter a token count (for example `131072`)
or `auto` to follow model capacity. Per-model overrides and smaller loaded-server limits still apply.
Local MLX models (and LM Studio, with a subset of these controls) additionally expose top-k, min-p, XTC, seed, repetition/presence/frequency penalties with
their windows, and chat-template arguments; LM Studio rejects XTC and chat-template arguments. For an MLX model, every option its
chat template reads (for example `enable_thinking`) gets its own row: flags toggle with ←/→, options the template compares against
cycle through those values, and other options take typed text. **All template arguments** still edits the whole table as TOML.
MLX models also get **MLX server** rows: a draft model for speculative decoding (←/→ cycles installed models that share the
tokenizer; Enter types any other), draft tokens, and KV-cache bits, group size and start offset, picked from their valid values.
In Dial Desktop, the settings button beside a model in the model picker edits these same rows for that model
without switching to it. Every row there is an input, switch or menu; template arguments are added as a name and a value.
Settings that depend on each other change together: turning Claude thinking on sets a budget and clears temperature and top-p,
and clearing the draft model or KV-cache bits clears the rows that need them. OpenRouter models also get provider routing and
price limits, Gemini models get explicit caching, and **Model support** declares what an endpoint accepts.
Ollama models get a **Keep alive** row. Those request controls are never sent to cloud providers. Startup options of externally
managed servers belong to those servers, not this page.

## Model capability icons and image previews

Model rows include monochrome icons at the right for vision, tool use, reasoning and embeddings, with a legend and capability
labels in the highlighted model's details. Each chat capability keeps a fixed slot, so an icon stays in its column from
row to row. ASCII themes use `V`, `T`, `R` and `E`. `?` means metadata is
unknown. Typing `vision`, `tools` or `reasoning` searches supported capabilities as well as names.
Selecting a provider that is not ready shows its state and reason beside the provider name.
Local capability declarations come from downloaded configuration and chat templates; discovery does
not start inference or load weights to produce these badges.

Viewed images and user image attachments also appear as compact inline terminal thumbnails, up to
80 columns by 16 rows, with their filename and original dimensions. Previews preserve proportions,
shrink for narrow terminals and remain in scrollback. iTerm2, Kitty and Ghostty receive a sharper
native image preview; other terminals and multiplexers use portable colored cells. Image decoding
runs on a worker while input and interruption remain responsive. The model receives the original
image bytes independently of preview size; supported cloud image requests use high detail.
