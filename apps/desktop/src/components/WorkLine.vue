<script setup lang="ts">
// Everything Dial did for one answer, on one line. While it works, the line says what is happening
// now and the plan's current step shows its latest note. When it ends, the line says what was done.
// Opening it lists every note, call and status line, under the plan step they belong to.
import { computed } from 'vue';
import { codeParts } from '../codeParts';
import { linkedPath } from '../linkedPath';
import { relativeTo } from '../paths';
import { liveHeadline, resultImages, runActivity, runSummary } from '../toolFolds';
import { mergedRun, workResult, workStages, type TurnWork, type WorkItem } from '../turnWork';
import type { turnProgress } from '../turnProgress';
import type { Review } from '../turnReview';
import type { Task } from '../types';
import CommandFailure from './CommandFailure.vue';
import GeneratedImage from './GeneratedImage.vue';
import Icon from './Icon.vue';
import QuestionPlace from './QuestionPlace.vue';
import Reveal from './Reveal.vue';
import SteadyHeight from './SteadyHeight.vue';
import SwapText from './SwapText.vue';

const props = defineProps<{
  work: TurnWork;
  root: string;
  open: boolean;
  /** The turn is still running and this is where its work goes. */
  live: boolean;
  /** The engine went away: a call still running will never report back. */
  stalled: boolean;
  progress: ReturnType<typeof turnProgress>;
  /** The open question to show here, where the work paused for it. */
  question?: string | null;
  plan?: Task[] | null;
  /** The first entry seen under each plan step. */
  began?: ReadonlyMap<string, number>;
  /** The turn's last segment lists the whole plan; earlier ones only the steps they worked on. */
  whole: boolean;
  /** The turn went on to answer. */
  answered?: boolean;
  /** The turn's recorded result, when this is all of its work. */
  review?: Review;
}>();
const emit = defineEmits<{ toggle: [event: MouseEvent] }>();
defineSlots<{
  item(props: { item: WorkItem; mode: 'flat' | 'live' }): unknown;
  progress(): unknown;
}>();

const run = computed(() => mergedRun(props.work));
const activity = computed(() => runActivity(run.value));
const busy = computed(() => props.live && activity.value.running);
const waiting = computed(() => props.live && !!props.progress?.waiting);
const interrupted = computed(() => props.stalled && activity.value.running);
const result = computed(() => workResult(run.value, props.root, props.review, props.answered));
const failures = computed(() => props.live ? [] : result.value.failures);
const images = computed(() => [...new Set(run.value.tools.flatMap(resultImages))]);
const linked = computed(() => linkedPath.value !== null && !props.open
  && run.value.tools.some(tool => tool.changedPaths.some(path => relativeTo(props.root, path) === linkedPath.value)));

type Step = 'done' | 'now' | 'wait' | 'next' | 'blocked' | 'dropped';
function step(status: string): Step {
  if (status === 'completed') return 'done';
  if (status === 'blocked') return 'blocked';
  if (['abandoned', 'cancelled', 'skipped'].includes(status)) return 'dropped';
  return status === 'in_progress' && props.live ? waiting.value ? 'wait' : 'now' : 'next';
}
const split = computed(() => workStages(props.work.items, props.plan ?? [], props.began ?? new Map()));
const stages = computed(() => split.value.stages.map(stage => ({ ...stage, step: step(stage.status) }))
  .filter(stage => props.whole || stage.items.length));
const planned = computed(() => stages.value.length > 0);
const current = computed(() => stages.value.find(stage => stage.step === 'now' || stage.step === 'wait'));

/** What is happening this moment: a call, or the model's own phase. */
const now = computed(() => waiting.value ? props.progress!.label
  : busy.value ? liveHeadline(run.value, activity.value.current) : props.progress?.label ?? 'Thinking…');
const status = computed(() => {
  if (interrupted.value) return `Interrupted · ${result.value.text}`;
  return props.live ? now.value : result.value.text;
});
/** While the plan has a current step, that step says what is happening and holds the controls. */
const headed = computed(() => !props.live || !current.value);
const hint = computed(() => props.work.items.length ? `${props.open ? 'Hide' : 'Show'} the work: ${runSummary(run.value)} (⌥-click: all)` : undefined);
const orb = computed(() => interrupted.value ? 'stop' : waiting.value ? 'wait' : props.live ? 'now' : failures.value.length ? 'bad' : 'done');

/** Live and closed: only the newest note, and the controls of the call that is running. */
const latest = computed(() => {
  if (!props.live || props.open) return [];
  const items = props.work.items, out: { item: WorkItem; mode: 'live' }[] = [];
  const note = items.filter(item => item.kind === 'note' && !item.entry.abandoned).at(-1);
  if (note) out.push({ item: note, mode: 'live' });
  if (!busy.value) return out;
  const active = items.filter(item => item.kind === 'run' && item.run.tools.some(tool => tool.state === 'running' && tool.activity !== 'ask')).at(-1);
  if (active) out.push({ item: active, mode: 'live' });
  return out;
});
</script>

<template>
  <section class="work" :class="{ live, open, linked, planned }" :data-o="orb" aria-label="Work">
    <Reveal><div v-if="headed" class="work-head">
      <button class="work-line" :aria-expanded="open" :disabled="!work.items.length" :title="hint" @click="emit('toggle', $event)">
        <span class="orb" aria-hidden="true">
          <svg class="spin" width="16" height="16" viewBox="0 0 16 16"><circle class="arc" cx="8" cy="8" r="6.3" /></svg>
          <Icon class="ok" name="check" :size="16" /><Icon class="no" name="cross" :size="13" /><i />
        </span>
        <SwapText class="status" :text="status" />
        <span v-for="label in failures" :key="label" class="badge failed" :title="label">{{ label }}</span>
        <Icon v-if="work.items.length" class="chev" name="chevronRight" :size="12" />
      </button>
      <slot v-if="live && !busy && !waiting" name="progress" />
    </div></Reveal>

    <CommandFailure v-if="!open && failures.length" class="first-error" :tools="run.tools" :recovered="run.recovered" />

    <Reveal><div v-if="!open && !live && images.length" class="thumbs">
      <GeneratedImage v-for="path in images" :key="path" :path="path" compact />
    </div></Reveal>

    <Reveal><div v-if="open && split.before.length" class="items">
      <template v-for="item in split.before" :key="item.index"><slot name="item" :item="item" mode="flat" /></template>
    </div></Reveal>

    <Reveal><ol v-if="planned && (live || open)" class="stages" role="list" aria-label="Plan">
      <li v-for="(stage, i) in stages" :key="i" class="step" :data-s="stage.step" :aria-current="stage === current ? 'step' : undefined">
        <svg class="node" width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
          <circle class="ring" cx="8" cy="8" r="6.3" /><circle class="arc" cx="8" cy="8" r="6.3" /><path class="tick" d="m5 8.3 2.1 2.1L11.2 6" />
        </svg>
        <div class="goal">
          <span :class="stage.step === 'blocked' || stage.step === 'dropped' ? 'reason' : 'sr-only'">{{ stage.status.replaceAll('_', ' ') }}: </span>
          <span class="text"><template v-for="(part, n) in codeParts(stage.text)" :key="n"><code v-if="part.code">{{ part.text }}</code><template v-else>{{ part.text }}</template></template></span>
        </div>
        <Reveal><div v-if="open && stage.items.length" class="items">
          <template v-for="item in stage.items" :key="item.index"><slot name="item" :item="item" mode="flat" /></template>
        </div></Reveal>
        <SteadyHeight :on="!open && stage === current">
        <Reveal><div v-if="!open && stage === current && latest.length" class="live-step">
          <template v-for="{ item, mode } in latest" :key="item.kind"><slot name="item" :item="item" :mode="mode" /></template>
        </div></Reveal>
        </SteadyHeight>
        <QuestionPlace v-if="question && stage === current" :question="question" />
        <Reveal><div v-if="stage === current && (!waiting || open)" class="act-line">
          <button class="work-line act" :aria-expanded="open" :disabled="!work.items.length" :title="hint" @click="emit('toggle', $event)">
            <SwapText :text="now" /><Icon v-if="work.items.length" class="chev" name="chevronRight" :size="12" />
          </button>
          <slot v-if="!busy && !waiting" name="progress" />
        </div></Reveal>
      </li>
    </ol></Reveal>

    <SteadyHeight :on="!open && live && !current">
      <Reveal><div v-if="!open && live && !current && latest.length" class="live-items">
        <template v-for="{ item, mode } in latest" :key="item.kind"><slot name="item" :item="item" :mode="mode" /></template>
      </div></Reveal>
    </SteadyHeight>
    <QuestionPlace v-if="question && !current" class="ask" :question="question" />
  </section>
</template>

<style scoped>
.work { font-size: var(--text-ui); color: var(--text-muted); }
.work-head { display: flex; flex-wrap: wrap; align-items: center; gap: 0 var(--space-sm-md); }
.work-line {
  display: flex; align-items: center; gap: 10px; min-width: 0; max-width: 100%;
  padding: 4px 10px 4px 0; border-radius: var(--radius-sm); text-align: left; line-height: 20px;
  color: inherit; transition: color var(--dur-base) var(--ease);
}
.work-line:disabled { opacity: 1; cursor: default; }
.work-line:hover:not(:disabled), .work.open .work-line, .work.linked .work-line { color: var(--text-strong); }
.work-line:focus-visible { outline: 1px solid var(--focus-border); outline-offset: 2px; }
.badge.failed { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--danger); font-size: var(--text-sm); }
.chev { flex: none; color: var(--text-faint); transition: transform var(--dur-move) var(--move); }
.work.open .chev { transform: rotate(90deg); }

/* One mark that carries progress, waiting and the result, one at a time. */
.orb { flex: none; display: grid; place-items: center; width: 16px; height: 16px; }
.orb > * { grid-area: 1 / 1; opacity: 0; transform: scale(.5); transition: opacity var(--dur-slow) var(--ease), transform var(--dur-slow) var(--ease); }
.arc { fill: none; stroke: var(--text-strong); stroke-width: 1.6; stroke-linecap: round; stroke-dasharray: 12 40; transform-origin: 8px 8px; }
.orb i { width: 8px; height: 8px; border-radius: 50%; background: var(--warning); }
[data-o="stop"] .orb i { background: none; box-shadow: inset 0 0 0 1.6px var(--text-faint); }
.orb .ok { color: var(--success); }
.orb .no { color: var(--danger); }
[data-o="done"] .ok, [data-o="bad"] .no, [data-o="now"] .spin, [data-o="wait"] .orb i, [data-o="stop"] .orb i { opacity: 1; transform: none; }
[data-o="now"] .orb .arc { animation: spin 1.1s linear infinite; }
[data-o="wait"] .status { color: var(--text-strong); }
[data-o="now"] .status :deep(.words), .act :deep(.words) {
  background: linear-gradient(100deg, var(--text-muted) 35%, var(--text-strong) 50%, var(--text-muted) 65%) 100% 0 / 280% 100%;
  -webkit-background-clip: text; background-clip: text; color: transparent; animation: sheen 2s linear infinite;
}
@keyframes sheen { to { background-position: -40% 0; } }
@keyframes spin { to { transform: rotate(360deg); } }

.stages { list-style: none; margin: 0; padding: 6px 0 2px; }
.step { position: relative; padding: 0 0 14px 30px; }
.step:last-child { padding-bottom: 0; }
.step:not(:last-child)::before, .step:not(:last-child)::after {
  content: ""; position: absolute; left: 7.5px; top: 23px; bottom: -1px; width: 1px; background: var(--border-strong);
}
.step:not(:last-child)::after { background: var(--success); opacity: .7; transform: scaleY(0); transform-origin: top; transition: transform var(--dur-move) var(--move); }
.step[data-s="done"]:not(:last-child)::after { transform: none; }
.node { position: absolute; left: 0; top: 4px; overflow: visible; }
.ring { fill: none; stroke: var(--border-strong); stroke-width: 1.4; transition: stroke var(--dur-slow) var(--ease), fill var(--dur-slow) var(--ease); }
.node .arc { opacity: 0; transition: opacity var(--dur-slow) var(--ease); }
.tick { fill: none; stroke: var(--success); stroke-width: 1.7; stroke-linecap: round; stroke-linejoin: round; stroke-dasharray: 12; stroke-dashoffset: 12; transition: stroke-dashoffset var(--dur-slow) .06s var(--ease); }
[data-s="now"] .arc { opacity: 1; animation: spin 1.1s linear infinite; }
[data-s="done"] .ring { stroke: transparent; fill: color-mix(in srgb, var(--success) 16%, transparent); }
[data-s="done"] .tick { stroke-dashoffset: 0; }
[data-s="wait"] .ring { stroke: var(--warning); fill: var(--warning); animation: call 1.8s ease-in-out infinite; }
[data-s="blocked"] .ring { stroke: var(--warning); }
@keyframes call { 50% { stroke-width: 6; stroke: color-mix(in srgb, var(--warning) 28%, transparent); } }
.goal { font-size: var(--text-md); line-height: 24px; font-weight: 500; color: var(--text-muted); overflow-wrap: anywhere; transition: color var(--dur-slow) var(--ease); }
[data-s="next"] .goal { color: var(--text-faint); }
[data-s="now"] .goal, [data-s="wait"] .goal, [data-s="blocked"] .reason { color: var(--text-strong); }
[data-s="dropped"] .text { text-decoration: line-through; }
.goal code { font: .88em var(--font-mono); padding: .1em .36em; border-radius: var(--radius-xs); background: var(--active); }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
/* As tall as the model's own status, so the plan holds still when a call starts or ends. */
.act-line { display: flex; flex-wrap: wrap; align-items: center; gap: 0 var(--space-sm-md); min-height: 30px; padding-top: 2px; }
.act { padding-block: 2px; font-size: var(--text-base); }
.act .chev { opacity: 0; transition: transform var(--dur-move) var(--move), opacity var(--dur-base) var(--ease); }
.act:is(:hover, :focus-visible, [aria-expanded="true"]) .chev { opacity: 1; }
@media (any-pointer: coarse) { .act .chev { opacity: 1; } }
.items, .live-step, .live-items { display: flow-root; }
.work > .items, .live-items { padding: 4px 0 2px 30px; }
.work > .ask { margin-left: 30px; }
.work > .first-error { padding-left: 30px; }
.thumbs { display: flex; flex-wrap: wrap; gap: 10px; padding: 8px 0 4px 30px; }
/* In a very short window the steps to come would push the current one out of view. */
@media (max-height: 480px) {
  .work:not(.open) .step[data-s="next"], .work:not(.open) .step[aria-current]::before { display: none; }
}
@media (max-width: 480px) { .work-line :is(.badge, .chev) { margin-left: -6px; } }
@media (prefers-reduced-motion: reduce) {
  .orb > *, .chev, .step::after, .ring, .tick, .goal { transition: none !important; }
  .arc, .ring, .status :deep(.words), .act :deep(.words) { animation: none !important; }
}
</style>
