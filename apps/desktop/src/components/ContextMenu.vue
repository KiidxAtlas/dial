<script setup lang="ts">
// The one context menu: session actions from a right-click or a "…" button. Closes on a choice,
// a click elsewhere, Esc, scrolling or the window losing focus. Arrow keys move through it.
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { ui, type MenuItem } from "../ui";
import Icon, { PATHS } from "./Icon.vue";

const root = ref<HTMLElement | null>(null);
const position = ref({ left: 0, top: 0 });

type Action = Exclude<MenuItem, { divider: true }>;
const isAction = (item: MenuItem): item is Action => !("divider" in item);
const submenu = ref<Action | null>(null);
const items = computed<MenuItem[]>(() => submenu.value ? [{ label: 'Back', run: back }, ...(submenu.value.submenu ?? [])] : (ui.menu?.items ?? []));
const hasRadioItems = computed(() => items.value.some(item => isAction(item) && item.checked !== undefined));
const icon = (name?: string) => (name && name in PATHS ? (name as keyof typeof PATHS) : null);
const prompt = ref<NonNullable<Action['prompt']> | null>(null);
const value = ref('');

function back() {
  submenu.value = null;
  void place();
}
function cancel() {
  const trigger = ui.menu?.anchor ?? ui.menu?.trigger;
  close();
  // A right click may come from a row wrapper rather than its interactive child.
  if (!(trigger instanceof HTMLElement) || !trigger.isConnected) return;
  const focusable = 'button:not(:disabled), a[href], input:not(:disabled), [tabindex]';
  const target = trigger.matches(focusable) ? trigger : trigger.querySelector<HTMLElement>(focusable);
  target?.focus({ preventScroll: true });
}

function submit() {
  const field = prompt.value;
  const name = value.value.trim();
  if (!ui.menu || !field || !name) return;
  cancel();
  field.submit(name);
}

function close() {
  ui.menu = null;
}

function choose(item: Action) {
  if (item.disabled) return;
  if (item.submenu) {
    submenu.value = item;
    void place();
    return;
  }
  if (item.prompt) {
    item.prompt.prepare?.();
    prompt.value = item.prompt;
    value.value = item.prompt.initialValue ?? '';
    void place();
    return;
  }
  // Restore first so the action can move focus to its own editor or dialog.
  cancel();
  item.run();
}

/** Keep the menu inside the window. */
async function place() {
  await nextTick();
  const el = root.value;
  const menu = ui.menu;
  if (!el || !menu) return;
  const { width, height } = el.getBoundingClientRect();
  // Flipped up, a menu clears its button instead of covering it.
  const above = menu.anchor ? menu.anchor.getBoundingClientRect().top - 4 : menu.y;
  position.value = {
    left: Math.max(8, Math.min(menu.x, window.innerWidth - width - 8)),
    top: menu.y + height > window.innerHeight - 8 ? Math.max(8, above - height) : menu.y,
  };
  if (prompt.value) {
    const input = el.querySelector('input');
    input?.focus({ preventScroll: true });
    if (prompt.value.initialValue !== undefined) input?.select();
  } else {
    el.querySelector<HTMLElement>('button:not(:disabled)')?.focus({ preventScroll: true });
  }
}

function onKey(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    if (!event.isComposing) submenu.value && !prompt.value ? back() : cancel();
  } else if (prompt.value && event.key === 'Tab' && !event.ctrlKey && !event.metaKey && !event.altKey) {
    const controls = root.value?.querySelectorAll<HTMLElement>('input, button:not(:disabled)');
    if (!controls?.length) return;
    event.preventDefault();
    event.stopPropagation();
    const index = Array.from(controls).indexOf(document.activeElement as HTMLElement);
    controls[(index + (event.shiftKey ? -1 : 1) + controls.length) % controls.length]?.focus();
  } else if (!prompt.value && event.key === 'Tab') {
    // Let the browser tab on from the trigger, not through the popup at the end of the document.
    cancel();
  } else if (!prompt.value && ['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) {
    event.preventDefault();
    const buttons = [...(root.value?.querySelectorAll<HTMLElement>('button:not(:disabled)') ?? [])];
    const at = buttons.indexOf(document.activeElement as HTMLElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : event.key === 'ArrowDown' ? at + 1 : at - 1;
    buttons[(next + buttons.length) % buttons.length]?.focus();
  }
}

function onOutside(event: MouseEvent) {
  const anchor = ui.menu?.anchor;
  if (hasRadioItems.value && anchor?.getAttribute('aria-expanded') === 'true' && anchor.contains(event.target as Node)) return;
  if (root.value && !root.value.contains(event.target as Node)) close();
}
let triggerBox: DOMRect | undefined;
function onScroll(event: Event) {
  const target = event.target;
  const trigger = ui.menu?.trigger;
  // Only scrolling that can move the menu's trigger should dismiss it. An
  // unrelated transcript can auto-scroll continuously during a running turn.
  if (target !== document && (!(target instanceof Element) || target === root.value || (trigger && !target.contains(trigger)))) return;
  // Focusing a partially visible row can queue a scroll event before the menu opens.
  const box = trigger?.getBoundingClientRect();
  if (triggerBox && box && box.x === triggerBox.x && box.y === triggerBox.y) return;
  close();
}

function listen(on: boolean) {
  if (on) {
    document.addEventListener("mousedown", onOutside, true);
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("scroll", onScroll, true);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
  } else {
    document.removeEventListener("mousedown", onOutside, true);
    document.removeEventListener("keydown", onKey, true);
    document.removeEventListener("scroll", onScroll, true);
    window.removeEventListener("blur", close);
    window.removeEventListener("resize", close);
  }
}

watch(
  () => ui.menu,
  (menu, before) => {
    triggerBox = menu?.trigger?.getBoundingClientRect();
    prompt.value = null;
    submenu.value = null;
    value.value = '';
    if (menu && !before) listen(true);
    if (!menu && before) listen(false);
    if (!menu) return;
    const only = menu.items.length === 1 && menu.items[0];
    if (only && isAction(only) && only.prompt && !only.disabled) choose(only);
    else void place();
  },
);
onBeforeUnmount(() => listen(false));
</script>

<template>
  <Transition name="pop" @before-leave="el => el.setAttribute('inert', '')">
    <div
      v-if="ui.menu"
      ref="root"
      class="context-menu"
      :role="prompt ? 'dialog' : 'menu'"
      :aria-label="ui.menu.title ?? prompt?.label"
      :style="{ left: `${position.left}px`, top: `${position.top}px` }"
      @contextmenu.prevent
    >
      <div v-if="submenu || ui.menu.title" class="menu-title">{{ submenu?.label ?? ui.menu.title }}</div>
      <form v-if="prompt" class="menu-form" @submit.prevent="submit">
        <label>{{ prompt.label }}<input v-model="value" :maxlength="prompt.maxLength" :placeholder="prompt.placeholder" required /></label>
        <div class="form-actions">
          <button class="btn btn-secondary" type="button" @click="cancel">Cancel</button>
          <button class="btn btn-primary" type="submit" :disabled="!value.trim()">{{ prompt.confirm }}</button>
        </div>
      </form>
      <template v-for="(item, index) in prompt ? [] : items" :key="index">
        <div v-if="!isAction(item)" class="rule" role="separator" />
        <button
          v-else
          :role="item.checked === undefined ? 'menuitem' : 'menuitemradio'"
          :aria-checked="item.checked"
          tabindex="-1"
          :class="{ danger: item.danger }"
          :aria-haspopup="item.submenu ? 'menu' : undefined"
          :disabled="item.disabled"
          @click="choose(item)"
          @contextmenu.prevent.stop="item.context && choose(item.context)"
          @keydown.shift.f10.prevent="item.context && choose(item.context)"
        >
          <Icon v-if="icon(item.icon)" :name="icon(item.icon)!" :size="14" />
          <span class="label">{{ item.label }}</span>
          <kbd v-if="item.hint">{{ item.hint }}</kbd>
          <Icon v-if="item.submenu" name="chevronRight" :size="12" />
        </button>
      </template>
    </div>
  </Transition>
</template>

<style scoped>
.context-menu {
  position: fixed;
  /* Above every panel and the image viewer (75), below toasts (80). */
  z-index: var(--z-menu);
  min-width: 200px;
  max-height: calc(100vh - 16px);
  overflow-y: auto;
  overscroll-behavior: contain;
  max-width: calc(100vw - 16px);
  padding: var(--space-xs);
  border-radius: var(--radius-md);
  background: var(--raised);
  box-shadow: var(--shadow-pop);
}
/* Translate only: place() measures the menu before the first frame. */
.pop-enter-active, .pop-leave-active {
  transition: opacity var(--dur-fast) var(--ease), transform var(--dur-fast) var(--ease);
}
.pop-leave-active { pointer-events: none; }
.pop-enter-from, .pop-leave-to {
  opacity: 0;
  transform: translateY(-3px);
}
.menu-title { padding: 7px 10px; font-size: var(--text-xs); color: var(--text-muted); font-weight: 600; }
.context-menu[role="dialog"] { width: min(380px, calc(100vw - 16px)); }
.menu-form input { min-width: 0; }
.menu-form { display: grid; gap: var(--space-md); padding: var(--space-xs) var(--space-sm) var(--space-sm); }
.menu-form label { display: grid; gap: var(--space-xs); font-size: var(--text-sm); color: var(--text-muted); }
.menu-form input { padding: var(--space-xs-sm) var(--space-sm); border: 1px solid var(--border-strong); border-radius: var(--radius-sm); background: var(--surface); color: var(--text); }
.form-actions { display: flex; justify-content: flex-end; gap: var(--space-xs-sm); }
button:is([role="menuitem"], [role="menuitemradio"]) {
  display: flex;
  align-items: center;
  gap: var(--space-sm-md);
  width: 100%;
  height: 30px;
  padding: 0 var(--space-sm-md);
  border-radius: var(--radius-sm);
  font-size: var(--text-base);
  color: var(--text);
  text-align: left;
  transition: background-color var(--dur-fast) var(--ease);
}
button svg {
  color: var(--text-faint);
}
button:is([role="menuitem"], [role="menuitemradio"]):hover:not(:disabled),
button:is([role="menuitem"], [role="menuitemradio"]):focus-visible {
  background: var(--hover);
  outline: none;
}
button.danger,
button.danger svg {
  color: var(--danger);
}
button:disabled {
  opacity: var(--disabled);
}
.label {
  flex: 1;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
kbd {
  font-family: var(--font-ui);
  font-size: var(--text-xs);
  color: var(--text-faint);
}
.rule {
  height: 1px;
  margin: var(--space-xs) var(--space-xs-sm);
  background: var(--border);
}
</style>
