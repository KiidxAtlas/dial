<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, toRefs, watch } from "vue";
import { revealIn, trackOverflow } from "../scrollFade";
import type { Answer, OpenSnapshot, Question, QuestionItem } from "../types";
import { engine, files, showToast } from "../bridge";
import { addBlobs, addPaths, IMAGE_FILE } from "../attachments";
import { imageMime } from "../attachmentFormats";
import { readingFiles } from "../draftInput";
import { clearSuggestion, closeQuestionDraft, questionDraft, questionOwner } from "../questionDrafts";
import { denyKeyLabel, isDenyKey } from "../approvalKeys";
import { decisionOwnsKeys } from "../decisionKeys";
import { draftFor } from "../drafts";
import AttachmentChip from "./AttachmentChip.vue";
import Icon from "./Icon.vue";

const props = defineProps<{ snap: OpenSnapshot; question: Question; /** Shown in the work, not above the message box. */ inline?: boolean }>();

// Composer keys the card by worker and question, not by the changing snapshot.
const owner = questionOwner(props.snap);
const form = questionDraft(owner, props.question);
const { picks, step } = toRefs(form);
const sent = computed(() => form.reply !== null);
const replyStatus = { sending: 'Sending…', skipping: 'Skipping…', sent: 'Answers sent', skipped: 'Skipped · no answers sent' };
/** Images need a model that can see them; unknown (`null`) is allowed and the engine decides. */
const canAttach = computed(() => props.snap.model?.acceptsImages !== false);
const presentation = ref<"pending" | "accepted" | "failed">("pending");
let presentationAttempt = 0;
/** With several questions, the one on screen; they are answered one at a time. */
const item = computed(() => props.question.items[Math.min(step.value, props.question.items.length - 1)]);
const pick = computed(() => item.value && picks.value[item.value.id]);
const radioIndex = computed(() => Math.max(0, item.value.options.findIndex(option => option.label === pick.value?.selected[0])));
const custom = ref<HTMLInputElement | null>(null);
watch(() => pick.value?.custom, text => {
  if (text?.trim()) clearSuggestion(pick.value);
});
const last = computed(() => step.value >= props.question.items.length - 1);
/** The scrolling question: its edges fade where more options wait (scrollbars hide at rest). */
const scrollBox = ref<HTMLElement | null>(null);
/** Options cut off below the scroller, so a short window says how many more there are. */
const hiddenOptions = ref(0);
function cutOff(box: HTMLElement) {
  const bottom = box.getBoundingClientRect().bottom;
  return [...box.querySelectorAll<HTMLElement>(".option")].filter(o => o.getBoundingClientRect().bottom > bottom + 1);
}
function countHidden() {
  hiddenOptions.value = scrollBox.value ? cutOff(scrollBox.value).length : 0;
}
watch(scrollBox, (el, _, cleanup) => {
  if (!el) return void (hiddenOptions.value = 0);
  const stop = trackOverflow(el);
  const resize = new ResizeObserver(countHidden);
  resize.observe(el);
  for (const child of el.children) resize.observe(child);
  el.addEventListener("scroll", countHidden, { passive: true });
  countHidden();
  cleanup(() => { stop(); resize.disconnect(); el.removeEventListener("scroll", countHidden); });
}, { flush: "post" });
/** Bring the first cut-off option into view; focus stays where it was. */
function showMore() {
  const next = scrollBox.value && cutOff(scrollBox.value)[0];
  if (next) revealIn(scrollBox.value!, next, 12);
}
// Follow deliberate step changes, without stealing focus when a question arrives.
watch(step, () => {
  const option = scrollBox.value?.querySelector<HTMLButtonElement>('.option:not([tabindex="-1"])');
  (option ?? custom.value)?.focus();
}, { flush: "post" });

// Respect engine-emitted available_actions when present; fall back on legacy snapshots lacking `operation`.
const answerable = computed(() => {
  if (props.question.id === "") return false;
  const actions = props.question.operation?.available_actions;
  return !actions || actions.includes("reply");
});
const canPresent = computed(() => answerable.value && !props.snap.historyLoading
  && (props.snap.connection.state === "live" || props.snap.connection.state === "preview"));
async function present() {
  if (!canPresent.value) return;
  const attempt = ++presentationAttempt;
  presentation.value = "pending";
  const accepted = await engine.questionPresented(props.snap, props.question.id);
  if (attempt === presentationAttempt) presentation.value = accepted ? "accepted" : "failed";
}

// Presentation is specific to this view; the answer belongs to the question.
watch(canPresent, (_, __, cleanup) => {
  cleanup(() => { ++presentationAttempt; });
  if (canPresent.value) void present();
  else presentation.value = "pending";
}, { immediate: true, flush: "post" });

function toggle(item: QuestionItem, label: string) {
  const pick = picks.value[item.id];
  if (!pick || sent.value) return;
  pick.preselected = false;
  if (item.multi) {
    pick.selected = pick.selected.includes(label)
      ? pick.selected.filter((l) => l !== label)
      : [...pick.selected, label];
  } else {
    pick.selected = [label];
  }
}

/** One question with one answer: choosing it sends it. Text or images typed first are kept, so then
 *  the choice waits for Answer. */
const oneClick = computed(() => props.question.items.length === 1 && !!item.value?.options.length && !item.value.multi);
const typed = computed(() => !!pick.value && (!!pick.value.custom.trim() || pick.value.attachments.length > 0));
const chosen = computed(() => !!pick.value?.selected.length && !pick.value.preselected);
function choose(item: QuestionItem, label: string) {
  toggle(item, label);
  if (oneClick.value && !typed.value) void submit();
}

function clearChoice() {
  pick.value.selected = [];
  pick.value.preselected = false;
  custom.value?.focus();
}

function navigateOption(event: KeyboardEvent, index: number) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.isComposing) return;
  const { options, multi } = item.value;
  let target: number;
  switch (event.key) {
    case "Home": target = 0; break;
    case "End": target = options.length - 1; break;
    case "ArrowLeft": case "ArrowUp": target = (index + options.length - 1) % options.length; break;
    case "ArrowRight": case "ArrowDown": target = (index + 1) % options.length; break;
    default: return;
  }
  event.preventDefault();
  if (!multi) toggle(item.value, options[target].label);
  scrollBox.value?.querySelectorAll<HTMLButtonElement>(".option")[target]?.focus();
}

/** Whether `item` can be sent: a single choice needs a pick, text or an image; "any that apply" may be none. */
function done(item: QuestionItem) {
  const pick = picks.value[item.id];
  return !!pick && (item.multi || pick.selected.length > 0 || pick.custom.trim() !== "" || pick.attachments.length > 0);
}

const readyToAnswer = computed(() => canPresent.value && presentation.value === "accepted" && !sent.value);
const canSubmit = computed(() => readyToAnswer.value && !form.reading && props.question.items.every(done));

async function chooseImages(item: QuestionItem) {
  const pick = picks.value[item.id];
  if (!pick || sent.value) return;
  try {
    await readingFiles(form, async () => {
      const paths = (await files.chooseFiles()).filter((path) => IMAGE_FILE.test(path));
      await addPaths(pick, paths);
      if (pick.attachments.length) clearSuggestion(pick);
    });
  } catch (error) {
    showToast(`Could not attach the image: ${error}`);
  }
}

/** Pasting an image into the answer attaches it; text pastes stay normal. */
function onPaste(item: QuestionItem, event: ClipboardEvent) {
  const pick = picks.value[item.id];
  const images = Array.from(event.clipboardData?.files ?? []).filter((f) => imageMime(f));
  if (!pick || sent.value || !images.length || !canAttach.value) return;
  event.preventDefault();
  void readingFiles(form, async () => {
    await addBlobs(pick, images);
    if (pick.attachments.length) clearSuggestion(pick);
  });
}

function detach(item: QuestionItem, key: string) {
  const pick = picks.value[item.id];
  if (pick && !sent.value) pick.attachments = pick.attachments.filter((a) => a.key !== key);
}

async function submit() {
  if (!canSubmit.value) return;
  const answers: Answer[] = props.question.items.map((item) => {
    const pick = picks.value[item.id];
    const custom = pick.custom.trim();
    const images = pick.attachments.flatMap((a) => (a.path !== null ? [a.path] : []));
    const inlineImages = pick.attachments.flatMap((a) => (a.data !== null ? [a.data] : []));
    return { id: item.id, selected: pick.selected, custom: custom || null, images, inlineImages };
  });
  await reply('sending', () => engine.answerQuestion(props.snap, props.question.id, answers));
}

async function skip() {
  if (!readyToAnswer.value) return;
  await reply('skipping', () => engine.skipQuestion(props.snap, props.question.id));
}

const card = ref<HTMLElement | null>(null);
const mac = computed(() => props.snap.platform === "macos");
const skipKey = computed(() => denyKeyLabel(mac.value));
/** The key that denies a request also skips a question; a request on screen takes it first. */
function onSkipKey(event: KeyboardEvent) {
  if (event.defaultPrevented || props.snap.approvals.length || !answerable.value || !isDenyKey(event, mac.value)) return;
  const draft = draftFor(props.snap);
  if (!decisionOwnsKeys(card.value, !draft.text && !draft.attachments.length)) return;
  event.preventDefault();
  event.stopPropagation();
  if (!event.repeat) void skip();
}
onMounted(() => window.addEventListener("keydown", onSkipKey, true));
onUnmounted(() => window.removeEventListener("keydown", onSkipKey, true));

async function reply(action: 'sending' | 'skipping', send: () => Promise<boolean>) {
  form.reply = action;
  if (await send()) {
    form.reply = action === 'skipping' ? 'skipped' : 'sent';
    closeQuestionDraft(owner, form);
  } else form.reply = null;
}

/** Short answers with nothing to explain sit side by side. */
const brief = computed(() => !!item.value?.options.every(option => !option.description && !option.preview && option.label.length <= 32));

/** Enter moves to the next question, and on the last one sends every answer. */
function next() {
  if (!item.value || !done(item.value)) return;
  if (last.value) submit();
  else step.value++;
}

// Advancing moves focus. A held key must not activate the newly focused answer.
function guardEnter(event: KeyboardEvent) {
  if (event.repeat && !event.isComposing) {
    event.preventDefault();
    event.stopPropagation();
  }
}

function onKey(event: KeyboardEvent) {
  if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
    event.preventDefault();
    next();
  }
}
</script>

<template>
  <section ref="card" class="card question" :class="{ sent, inline, quick: oneClick }" aria-live="polite" @keydown.enter.capture="guardEnter">
    <!-- Only the question scrolls, so the actions stay in reach. -->
    <div v-if="item" :key="item.id" ref="scrollBox" class="items scroll-x">
      <div class="item">
        <div class="ask">
          <div v-if="!oneClick && (item.header || question.items.length > 1)" class="context">
            <span v-if="item.header" class="header">{{ item.header }}</span>
            <span v-if="question.items.length > 1" class="count">Question {{ step + 1 }} of {{ question.items.length }}</span>
          </div>
          <p role="heading" aria-level="3">{{ item.text }}</p>
        </div>
        <div v-if="answerable && item.options.length && (!oneClick || (chosen && !sent))" class="hint">
          <template v-if="!oneClick">{{ item.multi ? "Choose any that apply" : "Choose one" }}</template>
          <button v-if="!item.multi && pick?.selected.length" class="clear" :disabled="sent" @click="clearChoice">Clear choice</button>
        </div>
        <div v-if="answerable" class="reply" :class="{ row: oneClick && brief }">
          <div v-if="item.options.length" class="options" :class="{ brief }" :role="item.multi ? 'group' : 'radiogroup'" :aria-label="item.text">
            <button
              v-for="(option, index) in item.options"
              :key="option.label"
              class="option"
              :class="{ on: picks[item.id]?.selected.includes(option.label) }"
              :role="item.multi ? 'checkbox' : 'radio'"
              :aria-checked="picks[item.id]?.selected.includes(option.label) ?? false"
              :tabindex="item.multi || index === radioIndex ? 0 : -1"
              @keydown="navigateOption($event, index)"
              :disabled="sent"
              @click="choose(item, option.label)"
            >
              <span class="mark" :class="item.multi ? 'box' : 'circle'">
                <Icon v-if="picks[item.id]?.selected.includes(option.label)" name="check" :size="11" />
              </span>
              <span class="body">
                <span class="label">
                  {{ option.label }}
                  <span v-if="index === item.recommended" class="suggested">{{ pick?.preselected ? 'Suggested · preselected' : 'Suggested' }}</span>
                </span>
                <span v-if="option.description" class="description">{{ option.description }}</span>
                <pre v-if="option.preview" class="preview">{{ option.preview }}</pre>
              </span>
            </button>
          </div>
          <div v-if="picks[item.id]" class="custom-row">
            <input
              ref="custom"
              v-model="picks[item.id].custom"
              class="custom"
              type="text"
              data-prose
              :disabled="sent"
              :aria-label="item.text"
              :placeholder="pick.selected.length && !pick.preselected ? 'Add details…' : oneClick ? 'Something else…' : item.options.length ? 'Or type your own answer…' : 'Type your answer…'"
              @keydown="onKey"
              @paste="onPaste(item, $event)"
            />
            <button
              v-if="canAttach"
              class="btn btn-secondary attach"
              :disabled="sent"
              title="Attach an image to your answer (or paste one)"
              aria-label="Attach an image"
              @click="chooseImages(item)"
            >
              <Icon name="image" :size="14" />
            </button>
          </div>
          <div v-if="picks[item.id]?.attachments.length" class="thumbs">
            <AttachmentChip v-for="a in picks[item.id].attachments" :key="a.key" :name="a.name" :url="a.url" :path="a.path" :disabled="sent" @remove="detach(item, a.key)" />
          </div>
        </div>
      </div>
    </div>

    <!-- Enter advances from the text field only; buttons retain their native activation. -->
    <div v-if="form.reply" class="actions" role="status">{{ replyStatus[form.reply] }}</div>
    <div v-else-if="answerable" class="actions">
      <button v-if="!last" class="btn btn-primary" :disabled="sent || !item || !done(item)" @click="next">
        Next <Icon name="chevronRight" :size="13" />
      </button>
      <button v-else-if="!oneClick || typed || chosen" class="btn btn-primary" :disabled="!canSubmit" @click="submit">
        <Icon name="check" :size="14" /> {{ question.items.length > 1 ? "Send answers" : "Answer" }}
      </button>
      <button v-if="step > 0" class="btn btn-secondary" :disabled="sent" @click="step--">Back</button>
      <button v-if="canPresent && presentation === 'failed'" class="btn btn-secondary" @click="present">Retry showing question</button>
      <span v-else-if="form.reading" class="hint">Attaching images…</span>
      <span v-else-if="presentation === 'pending'" class="hint">Waiting for Dial…</span>
      <span v-else-if="last ? canSubmit : item && done(item)" class="hint enter"><kbd aria-hidden="true">↩</kbd> {{ last ? "Enter sends" : "Enter continues" }}</span>
      <button v-if="hiddenOptions" class="more" type="button" @click="showMore">
        {{ hiddenOptions }} more {{ hiddenOptions === 1 ? "option" : "options" }} <Icon name="chevronDown" :size="12" />
      </button>
      <span class="grow" />
      <button class="btn btn-secondary" :disabled="!readyToAnswer" :title="`${question.items.length > 1 ? 'Continue without sending any answers' : 'Let Dial continue without an answer'} (${skipKey})`" :aria-keyshortcuts="mac ? 'Meta+Backspace' : 'Control+Backspace'" @click="skip">
        {{ question.items.length > 1 ? "Skip all" : "Skip" }}<kbd class="key" aria-hidden="true">{{ skipKey }}</kbd>
      </button>
    </div>
    <p v-else class="hint">This question can't be answered from the desktop app.</p>
  </section>
</template>

<style scoped>
.card {
  display: flex;
  flex-direction: column;
  /* Keep the prompt and Stop reachable, but leave room for a second described option. */
  max-height: min(55vh, max(180px, 100vh - 240px));
  container-type: inline-size;
  padding: var(--space-md-lg) var(--space-lg);
  border-radius: var(--radius-lg);
  background: var(--surface);
  border: 1px solid color-mix(in srgb, var(--warning) 45%, transparent);
  --tone: var(--warning);
}
/* The composer styles every card above it; a question keeps its own edge. */
.card.question { border-color: color-mix(in srgb, var(--warning) 45%, transparent); }
.context {
  display: flex;
  align-items: baseline;
  gap: var(--space-sm);
  margin-bottom: var(--space-xs);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.count {
  flex: none;
  margin-left: auto;
  font-variant-numeric: tabular-nums;
}
.items {
  --fade: 6px;
  min-height: 0;
  scroll-padding-block: 12px;
  overflow-wrap: anywhere;
  overflow: auto;
  margin-right: -6px;
  padding-right: var(--space-xs-sm);
}
.item > .hint {
  display: block;
  margin: var(--space-xs) 0 0;
}
.clear { margin-left: var(--space-sm); color: var(--text-muted); text-decoration: underline; }
.option:focus-visible, .custom:focus-visible { outline: 2px solid var(--focus-border); outline-offset: -2px; }
.key { margin-left: var(--space-xs-sm); padding: 0 var(--space-xs); border: 0; background: color-mix(in srgb, currentColor 14%, transparent); color: inherit; font-size: var(--text-xs); opacity: 0.7; }
/* A narrow card needs its width and height for the question and answers. */
@media (max-width: 520px) { .key { display: none; } }
.ask p {
  margin: 0;
  font-size: var(--text-input);
  font-weight: 550;
  color: var(--text-strong);
  user-select: text;
  -webkit-user-select: text;
}
.options {
  display: flex;
  flex-direction: column;
  gap: var(--space-xs);
  margin-top: var(--space-sm);
}
.option {
  display: flex;
  align-items: flex-start;
  gap: var(--space-sm-md);
  width: 100%;
  padding: var(--space-sm) var(--space-sm-md);
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  text-align: left;
  transition:
    background var(--dur-fast) var(--ease),
    border-color var(--dur-fast) var(--ease);
}
.reply.row { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-sm); margin-top: var(--space-md); }
.reply.row > * { margin-top: 0; }
.reply.row > .custom-row { flex: 1 1 200px; }
.quick .btn.attach { box-shadow: none; background: none; color: var(--text-faint); }
.quick .btn.attach:is(:hover, :focus-visible) { color: var(--text); background: var(--hover); }
.quick .actions { margin-top: var(--space-sm); }
.quick .actions .btn.btn-secondary { box-shadow: none; background: none; color: var(--text-muted); }
.quick .actions .btn.btn-secondary:hover:not(:disabled) { color: var(--text); background: var(--hover); }
.quick .actions .key { display: none; }
.card.inline { margin: var(--space-xs-sm) 0 var(--space-sm); }
.options.brief { flex-flow: row wrap; gap: var(--space-sm); }
.brief .option { width: auto; max-width: 100%; padding-block: 6px; }
.brief[role="radiogroup"] .mark { display: none; }
.brief[role="radiogroup"] .option.on { border-color: transparent; background: var(--primary); color: var(--bg); }
.brief[role="radiogroup"] .option.on .suggested { color: inherit; opacity: 0.75; }
.option:hover:not(:disabled) {
  background: var(--hover);
}
.option.on {
  border-color: var(--border-strong);
  background: var(--active);
}
.mark {
  flex: none;
  display: grid;
  place-items: center;
  width: 16px;
  height: 16px;
  margin-top: var(--space-xxs);
  border: 1.5px solid var(--border-strong);
  color: var(--bg);
}
.mark.circle {
  border-radius: 50%;
}
.mark.box {
  border-radius: var(--radius-xs);
}
.option.on .mark {
  border-color: var(--text);
  background: var(--text);
}
.body {
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
  min-width: 0;
}
.label {
  font-weight: 500;
}
.suggested {
  margin-left: var(--space-xs-sm);
  font-size: var(--text-sm);
  font-weight: 400;
  color: var(--accent);
}
/* A chosen option is a shade lighter, where the accent is too faint for this small label. */
.option.on .suggested {
  color: var(--text-muted);
}
.description {
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.preview {
  margin: var(--space-xs) 0 0;
  padding: var(--space-xs-sm) var(--space-sm);
  border-radius: var(--radius-sm);
  background: var(--bg);
  font: var(--text-mono) / 1.5 var(--font-mono);
  white-space: pre-wrap;
  word-break: break-word;
  max-height: 120px;
  overflow: auto;
}
.custom-row {
  display: flex;
  gap: var(--space-xs-sm);
  margin-top: var(--space-sm);
}
.custom {
  display: block;
  flex: 1;
  min-width: 0;
  padding: 7px 10px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border);
  background: var(--bg);
  color: var(--text);
  font: inherit;
  outline: none;
}
.attach {
  flex: none;
}
.thumbs {
  display: flex;
  flex-wrap: wrap;
  gap: var(--space-xs-sm);
  margin-top: var(--space-xs-sm);
}
.custom:focus {
  border-color: var(--border-strong);
}
.custom::placeholder {
  color: var(--text-faint);
}
.actions {
  flex: none;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-sm);
  margin-top: var(--space-md-lg);
}
.grow {
  flex: 1;
}
.more {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xxs);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.more:hover { color: var(--text); }
.hint {
  margin: var(--space-sm) 0 0;
  font-size: var(--text-sm);
  color: var(--text-faint);
}
.actions .hint {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  margin: 0;
}
.card:not(:has(.custom:focus)) .enter { display: none; }
@container (max-width: 380px) {
  .actions .enter { display: none; }
  .actions { gap: var(--space-xs); }
  .actions .btn { padding-inline: var(--space-sm); }
}
@media (max-height: 650px) {
  .card.question { padding-block: var(--space-sm); }
  .actions { margin-top: var(--space-xs-sm); }
  .option { padding-block: var(--space-xs); }
}
.sent {
  opacity: 0.75;
}
</style>
