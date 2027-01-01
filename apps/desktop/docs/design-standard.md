# Desktop design standard

Every screen uses the same parts for the same job. Before adding a style, find the job in the table below and use its part. If nothing fits, extend the shared part so every screen gets the change.

Colours, spacing, radii and text sizes are tokens in [`src/styles.css`](../src/styles.css). The default theme, Graphite, is neutral grey with one amber accent. Settings parts (`s-*`) live in [`src/components/settings/settings.css`](../src/components/settings/settings.css).

## One part per job

| Job | Use | Don't |
| --- | --- | --- |
| The main action of a view or form | `.btn .btn-primary`, ideally one per group | Fill a button with the accent |
| Any other standalone action | `.btn .btn-secondary` | Restyle `.btn` locally |
| A destructive standalone action | `.btn .btn-danger`, with confirmation or undo | Red text on an ordinary button |
| An action on a row | `.s-link` inside `.s-row` or `.s-actions`; add `.danger` to remove or delete | A local `.link` class |
| An action inside a sentence | `.s-link` | A button |
| An icon-only action | `.icon-btn` with an `aria-label` | A local close button |
| Choosing between views of one thing | `.segmented`, or `SSegmented` in Settings | Underlined or accent-coloured tabs |
| On or off | `SSwitch` | A new checkbox style |
| A short status beside a name | `.s-tag`, with `.ok`, `.warn` or `.bad` | A local pill |
| A settings page | `SPage`, `SGroup`, `SRow` | Local headings and cards |
| The top of a dialog | `.dialog-head`: title, optional sentence, Close last | A local title size, or an icon in the title |
| Loading | `LoadingRows` | A bare "Loading…" |
| A failed load | `ErrorNotice`, with a retry | Red text with no next step |
| Nothing here yet | `.s-empty`, saying what to do next | A blank area |

## Look

- **Accent:** amber marks what needs the user, is working now, or is switched on: the send button, progress, switches and checked boxes. Other buttons, selected tabs, focus rings and row actions stay neutral. Selection uses `--active` or `--raised`; a filled choice uses `--primary`.
- **Status:** `--success`, `--warning` and `--danger` carry meaning only, and always sit beside words.
- **Headings:** sentence case. Page titles use `--text-title`, dialog titles `--text-lg` and group titles `--text-base` at weight 600. No all-caps labels.
- **Focus:** the global `:focus-visible` ring uses `--focus-border`. A component changes only its offset, when the ring would be clipped.
- **Disabled:** `opacity: var(--disabled)`.
- **Motion:** use the `--dur-*` times with `--ease`, or `--dur-move` with `--move` for things that push their neighbours. Script animations use the matching constants in `src/disclosure.ts`. Only looping activity marks and one-off attention effects keep their own times.
- **Surfaces:** a small step in tone and a hairline border. Shadows are for things that float.

## Layout and wording

- Put what people need first at the top; put rare and expert options last or in a closed section.
- A row has its name and explanation on the left and its control on the right. On narrow windows the control drops below.
- Name a button after its result: "Add check", not "Submit". Use the same word for the same thing on every screen.
- Every setup task can be finished in the app. If a feature needs the terminal, say so and why.
- An empty, failed or unavailable screen says what happened and offers the next step.

## Before a UI change is done

1. Look at it in dark, light and a 400px-wide window.
2. Reach and use it with the keyboard alone.
3. Check its empty, loading, failed and disabled states.
4. Run `npm run typecheck`, `npm run test:logic` and the browser tests for that screen.

`src/styleTokens.test.mjs` blocks new raw colours, raw text sizes, unstyled controls, accent-filled buttons, accent focus rings, all-caps labels and local link or close buttons. Older exceptions are counted in `dev/audit/`; those counts may only go down.

The [UI audit](ui-audit/README.md) covers states, accessibility and zoom in depth. The project-wide interaction rules are in [`AGENTS.md`](../../../AGENTS.md#desktop-interaction-rules).
