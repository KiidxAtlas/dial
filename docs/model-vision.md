# Vision features: grounding and image embeddings

Two optional feature selections give tools their own vision models. Neither falls back to the main
model, and neither appears in the model-role picker. An absent selection leaves its feature off.

| Feature | Used by | Unconfigured |
| --- | --- | --- |
| `grounding` | `computer` `target.locate(description)` and `browser` `action=locate`: find a described UI element in a screenshot | Both calls fail with a message that names `/setup grounding` |
| `image_embedding` | The read-only `search.image` action, and a prompt-similarity line after `image_gen` writes an image | `search.image` is not offered and no similarity line is added |

Both features run on Dial's local MLX model server on Apple Silicon (the pinned `mlx-vlm` runtime) or
on any OpenAI-compatible endpoint (`chat-completions` protocol). Other protocols, such as Anthropic,
Responses or native Gemini, are refused with that message.

## Easy install

`/setup grounding` and `/setup image-embeddings` list the curated models. The guided `/setup` menu
has a row for each. `/setup <id>:<repo>` previews the download size, cache state and feature it
will set. `/setup grounding yes` (or `/setup grounding:<repo> yes`) runs the setup in the
background:

1. It installs Dial's MLX runtime first if `runtimes/python/.venv` is missing (macOS arm64; uv is needed).
2. It downloads the Hugging Face checkpoint into the shared model cache. A cached checkpoint is
   reused.
3. It saves the feature globally (`vision.grounding` or `vision.image_embedding`, with
   `provider = "mlx"`), replacing stale endpoint data in that layer, and reloads the running session.

A project-scoped feature selection still overrides the new global one, and the summary says so.
Configure either feature directly in configuration (including an OpenAI-compatible `base_url`):

```toml
[vision.grounding]
provider = "mlx"
model = "mlx-community/UI-Venus-1.5-2B-6bit"

[vision.image_embedding]
provider = "mlx"
model = "mlx-community/Qwen3-VL-Embedding-2B-8bit"
```

Curated models (sizes rounded):

| Feature | Model | Download | Notes |
| --- | --- | --- | --- |
| grounding | `mlx-community/UI-Venus-1.5-2B-6bit` | 2.5 GB | Default. Qwen3-VL based; answers in 0–1000 coordinates |
| grounding | `mlx-community/UI-TARS-1.5-7B-4bit` | 4.9 GB | Larger and slower. Qwen2.5-VL based; answers in resized-image pixels |
| image_embedding | `mlx-community/Qwen3-VL-Embedding-2B-8bit` | 2.7 GB | Default. 2048-dimension text and image vectors in one space |

## Grounding

The grounding model receives the screenshot (scaled to at most 1920 px on the long edge) and the
element description. Its reply is parsed according to the model family's coordinate convention:

- 0–1000 for Qwen3-VL and UI-Venus;
- smart-resized pixels for UI-TARS and Qwen2.5-VL;
- 0–1 for ShowUI;
- auto-detected otherwise.

The parsed point is then mapped back to screenshot pixels. The model is loaded on first use and
stays resident.

- **Computer:** `await target.locate("the blue Save button")` (JavaScript) or
  `target.locate(...)` (Python) captures the target, which becomes the input frame. It returns
  `{x, y, width, height, target, model}` in that screenshot's pixels. It never clicks: pass the
  point to `click` and check the result. Available on desktop, display and window targets.
- **Browser:** `action=locate` with `description` (at most 500 characters) captures the viewport.
  It returns `x`/`y` in viewport CSS pixels, ready for `click_at`. `full_page` is refused.

Grounding is a vision model's estimate. Verify each action with a screenshot.

Tool images larger than the 5 MiB model input limit are re-encoded as bounded previews before
attachment. The artifact is marked `preview: true`; its media type describes the retained bytes.
The preview does not change the native screenshot's capture frame or pointer coordinates, and
does not take the place of the exact bytes required by a native capture receipt.

## Image search

Call `search` with `action: "image"` to use the `image_search` owner. This action is read-only
and uses the existing owner permission rules. It is never a fallback for ranked or exact search.
It has three modes:

- `mode=text`: ranks images under `path` (default: the workspace root) against `query`.
- `mode=similar`: ranks images under `path` by likeness to the reference `image`. The reference
  itself is excluded.
- `mode=score`: scores each of `images` (at most 32) against the prompt `query`.

Scores are cosine similarities. Compare them within one call, not against fixed thresholds. The
scan:

- honours ignore files;
- skips hidden, `.git`, `node_modules`, `target`, `.venv` and protected Dial paths;
- reads PNG, JPEG, WebP and GIF files up to 20 MiB;
- considers at most 2,000 images per scope.

Vectors are cached by image content (SHA-256) and model identity in
`~/.dial/projects/<project>/image_embeddings.sqlite3`, outside the workspace. Each call embeds at
most 256 new images; repeat the call to include the rest.

After `image_gen` writes an image while image embeddings are configured, its result gains a line such as
`Prompt similarity 0.312 (…)`. If embedding fails, the line reports the error and the generated
image is kept.

## Limits

- The local route needs macOS on Apple Silicon. Elsewhere, serve the model from an
  OpenAI-compatible endpoint: vLLM or LM Studio for grounding, and a `/embeddings` endpoint that
  accepts `image_url` items for image embeddings.
- The embedding checkpoint declares the same architecture as a chat VLM. Dial starts it with an
  explicit embedding flag. Assigned to a chat role, it would not chat.
- Quality has been checked only on small local fixtures: a synthetic dialog, where Venus found
  Save within 6 px, and three images, where "a red circle" ranked the red circle first. This is
  not a benchmark.
