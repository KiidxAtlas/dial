<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import LoadingRows from "../LoadingRows.vue";
import { confirmation } from "../../confirmation";
import { showToast, snapshot } from "../../bridge";
import { ui } from "../../ui";
import {
  IDENTITY_ACCENTS,
  IDENTITY_ICONS,
  activeIdentityId,
  closeIdentityEditor,
  deleteIdentity,
  duplicateIdentity,
  identities,
  identityApi,
  loadIdentity,
  openIdentityEditor,
  refreshIdentities,
  setActiveIdentity,
  type MetaPatch,
} from "../../identities";
import Icon from "../Icon.vue";
import IdentityActions from "./IdentityActions.vue";
import IdentityAgents from "./IdentityAgents.vue";
import IdentityDocs from "./IdentityDocs.vue";
import IdentityFiles from "./IdentityFiles.vue";
import IdentityLinks from "./IdentityLinks.vue";

type Section = "agents" | "files" | "links" | "docs";

const props = defineProps<{ id: string }>();

/** The section opened from its overview card for full editing; null shows the four cards. */
const focus = ref<Section | null>(null);
const agentsCard = ref<InstanceType<typeof IdentityAgents> | null>(null);
const actionsCard = ref<InstanceType<typeof IdentityActions> | null>(null);

/** What a section shows: its card on the overview, its pane when it is the one open, else nothing. */
function viewOf(section: Section): "card" | "pane" | null {
  return focus.value === null ? "card" : focus.value === section ? "pane" : null;
}

const styleOpen = ref(false);
const savingMeta = ref(false);

const full = computed(() => (identities.current?.def.id === props.id ? identities.current : null));
const isActive = computed(() => activeIdentityId() === props.id);
const hasWorkspace = computed(() => !!snapshot.value?.workspace);

// Editable copies of the display title, addressing name, and description.
const titleDraft = ref("");
const addressNameDraft = ref("");
const descDraft = ref("");

watch(
  full,
  (val, prev) => {
    if (!val) return;
    const switched = prev?.def.id !== val.def.id;
    if (switched || titleDraft.value === prev?.def.name) titleDraft.value = val.def.name;
    if (switched || addressNameDraft.value === (prev?.def.addressName ?? "")) {
      addressNameDraft.value = val.def.addressName ?? "";
    }
    if (switched || descDraft.value === prev?.def.description) descDraft.value = val.def.description;
  },
  { immediate: true },
);

async function saveMeta(patch: MetaPatch) {
  if (!full.value) return;
  savingMeta.value = true;
  const id = props.id;
  try {
    const updated = await identityApi.update(id, patch);
    const summary = identities.list.find(item => item.id === id);
    if (summary) Object.assign(summary, updated.def);
    if (ui.identityEditorId === id) {
      if (patch.addressName === addressNameDraft.value) {
        addressNameDraft.value = updated.def.addressName ?? "";
      }
      identities.current = updated;
    }
    await refreshIdentities();
  } catch (error) {
    showToast(String(error));
  } finally {
    savingMeta.value = false;
  }
}

function commitTitle() {
  if (!full.value) return;
  const trimmed = titleDraft.value.trim();
  if (!trimmed) {
    titleDraft.value = full.value.def.name;
    return;
  }
  titleDraft.value = trimmed;
  if (trimmed !== full.value.def.name) void saveMeta({ name: trimmed });
}

function commitAddressName() {
  if (!full.value) return;
  const trimmed = addressNameDraft.value.trim();
  addressNameDraft.value = trimmed;
  if (trimmed !== (full.value.def.addressName ?? "")) void saveMeta({ addressName: trimmed });
}

function commitDescription() {
  if (!full.value) return;
  const trimmed = descDraft.value.trim();
  if (trimmed !== full.value.def.description) void saveMeta({ description: trimmed });
}

async function toggleActive() {
  const identity = full.value;
  if (!identity) return;
  const clear = isActive.value;
  try {
    await setActiveIdentity(clear ? null : identity.def.id);
    showToast(clear ? "Switched to default Dial" : `Switched this chat to ${identity.def.name}`);
  } catch (error) {
    showToast(String(error));
  }
}

async function doDuplicate() {
  try {
    const copy = await duplicateIdentity(props.id);
    await openIdentityEditor(copy.def.id);
    showToast(`Created ${copy.def.name}`);
  } catch (error) {
    showToast(String(error));
  }
}

async function doExport() {
  if (!full.value) return;
  try {
    if (await identityApi.export(props.id)) showToast(`Exported ${full.value.def.name}`);
  } catch (error) {
    showToast(`Could not export Identity: ${error}`);
  }
}

async function doDelete() {
  if (!full.value) return;
  try {
    if (await deleteIdentity(props.id, full.value.def.name)) showToast("Identity deleted");
  } catch (error) {
    showToast(String(error));
  }
}

watch(
  () => props.id,
  (id) => {
    focus.value = null;
    styleOpen.value = false;
    void loadIdentity(id);
  },
  { immediate: true },
);

function onKeydown(event: KeyboardEvent) {
  if (confirmation.value) return; // Let the confirmation dialog handle Escape before the editor.
  if (actionsCard.value?.isOpen()) return; // The action dialog handles Escape and stops other shortcuts.
  if (event.key === "Escape" && !event.isComposing) {
    if (styleOpen.value) {
      event.preventDefault();
      event.stopPropagation();
      styleOpen.value = false;
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    // Leaving with Esc keeps what the focused field holds, as clicking away does.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    if (focus.value) focus.value = null;
    else closeIdentityEditor();
  } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "s" && (focus.value === "agents" || focus.value === null) && agentsCard.value?.isDirty()) {
    event.preventDefault();
    void agentsCard.value.save();
  }
}

onMounted(() => window.addEventListener("keydown", onKeydown, true));
onBeforeUnmount(() => window.removeEventListener("keydown", onKeydown, true));
</script>
<template>
  <div class="editor" :style="{ '--id-accent': full?.def.accent || 'var(--accent)' }">
    <div v-if="identities.loadError" class="state">
      <p>{{ identities.loadError }}</p>
      <div class="state-actions">
        <button class="btn btn-secondary" @click="loadIdentity(props.id)">Retry</button>
        <button class="btn btn-secondary" @click="closeIdentityEditor()">Close</button>
      </div>
    </div>

    <LoadingRows v-else-if="!full" label="Loading Identity" :rows="4" />

    <template v-else>
      <header class="head">
        <div class="id-badge-wrap">
          <button
            type="button"
            class="id-badge"
            title="Change icon & color"
            aria-label="Change icon and color"
            @click="styleOpen = !styleOpen"
          >
            {{ full.def.icon || "✦" }}
          </button>
          <div v-if="styleOpen" class="style-pop">
            <div class="style-label">Icon</div>
            <div class="swatches icons">
              <button
                v-for="ic in IDENTITY_ICONS"
                :key="ic"
                type="button"
                class="swatch"
                :class="{ on: full.def.icon === ic }"
                @click="saveMeta({ icon: ic }); styleOpen = false"
              >{{ ic }}</button>
            </div>
            <div class="style-label">Accent</div>
            <div class="swatches colors">
              <button
                v-for="color in IDENTITY_ACCENTS"
                :key="color"
                type="button"
                class="color-dot"
                :class="{ on: full.def.accent === color }"
                :style="{ background: color }"
                @click="saveMeta({ accent: color }); styleOpen = false"
              />
            </div>
          </div>
        </div>

        <div class="title-col">
          <label class="name-field">
            <span>Identity title</span>
            <input
              v-model="titleDraft"
              class="name-input"
              maxlength="60"
              @blur="commitTitle"
              @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
            />
          </label>
          <label class="name-field">
            <span>Identity name</span>
            <input
              v-model="addressNameDraft"
              class="name-input address-name-input"
              maxlength="80"
              placeholder="Use the Identity title"
              aria-describedby="identity-name-help"
              @blur="commitAddressName"
              @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
            />
          </label>
          <small id="identity-name-help" class="name-help">Use with @ in chat or “Hey” in voice. Leave blank to use the title.</small>
          <input
            v-model="descDraft"
            class="desc-input"
            maxlength="280"
            placeholder="Short role or focus (e.g. Rust systems engineer, design reviewer…)"
            aria-label="Identity description"
            @blur="commitDescription"
            @keydown.enter.prevent="($event.target as HTMLInputElement).blur()"
          />
          <small v-if="full.def.changedByAgent">Changed by agent</small>
        </div>

        <div class="head-actions">
          <button
            v-if="hasWorkspace"
            type="button"
            class="btn"
            :class="isActive ? 'btn-active-id' : 'btn-primary'"
            :title="isActive ? 'Active in this chat — click to switch back to default Dial' : 'Activate this Identity in the current chat'"
            @click="toggleActive"
          >
            <Icon :name="isActive ? 'check' : 'identity'" :size="13" />
            {{ isActive ? "Active in chat" : "Use in chat" }}
          </button>
          <button type="button" class="icon-btn" title="Stack docs" aria-label="Stack docs" @click="focus = 'docs'">
            <Icon name="book" :size="15" />
          </button>
          <button type="button" class="icon-btn" title="Duplicate Identity" aria-label="Duplicate Identity" @click="doDuplicate">
            <Icon name="duplicate" :size="15" />
          </button>
          <button type="button" class="icon-btn" title="Export Identity…" aria-label="Export Identity" @click="doExport">
            <Icon name="download" :size="15" />
          </button>
          <button type="button" class="icon-btn danger" title="Delete Identity" aria-label="Delete Identity" @click="doDelete">
            <Icon name="trash" :size="15" />
          </button>
          <button type="button" class="icon-btn" title="Close (Esc)" aria-label="Close Identity editor" @click="closeIdentityEditor()">
            <Icon name="cross" :size="16" />
          </button>
        </div>
      </header>

      <div v-if="focus" class="focus-bar">
        <button type="button" class="back" title="Back to all resources (Esc)" @click="focus = null">
          <Icon name="arrowLeft" :size="13" /> All resources
        </button>
      </div>

      <!-- Overview: the four things an Identity knows, side by side, each editable in place. A
           section opened full size takes the whole body. The sections stay mounted either way, so
           what is typed in one survives the switch. -->
      <div :class="focus ? 'focused' : 'cards'">
        <IdentityAgents ref="agentsCard" :id="id" :agents-md="full.agentsMd" :view="viewOf('agents')" @open="focus = 'agents'" />
        <IdentityFiles :id="id" :files="full.def.files" :view="viewOf('files')" @open="focus = 'files'" />
        <IdentityLinks :id="id" :links="full.links" :view="viewOf('links')" @open="focus = 'links'" />
        <IdentityActions v-if="!focus" ref="actionsCard" :id="id" :actions="full.def.actions" />
        <IdentityDocs :id="id" :docs="full.docs" :view="focus === 'docs' ? 'pane' : null" />
      </div>
    </template>
  </div>
</template>

<style scoped>
.editor {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  background: var(--bg);
  color: var(--text);
  overflow: hidden;
}
.state {
  margin: auto;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-md);
  color: var(--text-muted);
  font-size: var(--text-base);
}
.state-actions { display: flex; gap: var(--space-sm); }

.head {
  display: flex;
  align-items: center;
  gap: var(--space-md);
  padding: 18px 22px 16px;
  border-bottom: var(--edge) solid var(--border);
  flex: none;
}
.id-badge-wrap { position: relative; flex: none; }
.id-badge {
  width: 48px;
  height: 48px;
  display: grid;
  place-items: center;
  border-radius: var(--radius-sm);
  font-size: var(--text-title);
  color: color-mix(in srgb, var(--id-accent), var(--ink) var(--glyph-shade));
  background: color-mix(in srgb, var(--id-accent) 18%, var(--raised));
  box-shadow: inset 0 0 0 var(--edge) var(--ink);
  transition: transform var(--dur-fast) var(--ease);
}
.id-badge:hover { transform: scale(1.04); }

.style-pop {
  position: absolute;
  top: calc(100% + 8px);
  left: 0;
  z-index: var(--z-popover);
  width: 224px;
  padding: var(--space-sm-md);
  border-radius: var(--radius-md);
  background: var(--surface, var(--bg));
  box-shadow: var(--shadow-pop), 0 0 0 1px var(--border-strong);
  display: flex;
  flex-direction: column;
  gap: var(--space-sm);
}
.style-label {
  font-size: var(--text-xs);
  font-weight: 600;
  color: var(--text-faint);
}
.swatches {
  display: flex;
  flex-wrap: wrap;
  gap: 5px;
}
.swatch {
  width: 28px;
  height: 28px;
  display: grid;
  place-items: center;
  border-radius: var(--radius-sm);
  font-size: var(--text-md);
  color: var(--text);
  background: var(--hover);
}
.swatch.on {
  color: var(--id-accent);
  box-shadow: inset 0 0 0 1.5px var(--id-accent);
}
.color-dot {
  width: 22px;
  height: 22px;
  border-radius: 999px;
}
.color-dot.on {
  box-shadow: 0 0 0 2px var(--bg), 0 0 0 4px var(--text);
}

.title-col {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
}
.name-field {
  display: flex;
  flex-direction: column;
  gap: var(--space-xxs);
  color: var(--text-muted);
  font-size: var(--text-sm);
}
.name-input {
  width: 100%;
  border: var(--edge) solid var(--ink);
  background: var(--surface);
  color: var(--text);
  font-size: var(--text-title);
  font-weight: 600;
  letter-spacing: -0.01em;
  padding: var(--space-xxs) var(--space-xs);
  border-radius: var(--radius-sm);
}
.name-input:focus { background: var(--hover); }
.address-name-input {
  font-size: var(--text-md);
  font-weight: 400;
}
.name-help { color: var(--text-muted); }
.desc-input {
  width: 100%;
  border: 0;
  outline: 0;
  background: transparent;
  color: var(--text-muted);
  font-size: var(--text-md);
  padding: var(--space-xxs) var(--space-xs);
  border-radius: var(--radius-sm);
}
.desc-input:focus { background: var(--hover); color: var(--text); }

.head-actions {
  display: flex;
  align-items: center;
  gap: var(--space-xs-sm);
  flex: none;
}
/* Header actions read like stamped labels: wide mono on an ink outline. */
.head-actions .btn {
  font-family: var(--font-label);
  font-weight: 700;
  border-radius: var(--radius-sm);
}
.head-actions .btn-primary {
  background: transparent;
  color: var(--text);
  box-shadow: inset 0 0 0 var(--edge) var(--ink);
}
.head-actions .btn-primary:hover:not(:disabled) {
  background: var(--hover);
}
.btn-active-id {
  background: color-mix(in srgb, var(--id-accent) 22%, transparent);
  color: var(--text);
  box-shadow: inset 0 0 0 var(--edge) var(--id-accent);
}
.btn-active-id:hover {
  background: color-mix(in srgb, var(--id-accent) 30%, transparent);
}

/* Overview: four cards in a 2×2 grid, as on the site. */
.cards {
  flex: 1;
  min-height: 0;
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  grid-template-rows: repeat(2, minmax(220px, 1fr));
  gap: 18px;
  padding: 22px 24px 24px;
  overflow-y: auto;
}
@media (max-width: 720px) {
  .cards { grid-template-columns: minmax(0, 1fr); grid-template-rows: none; grid-auto-rows: minmax(200px, auto); }
}
/* A section open full size fills the body below the back button. */
.focused {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

.focus-bar {
  flex: none;
  display: flex;
  align-items: center;
  padding: var(--space-sm) var(--space-md-lg) 0;
}
.back {
  display: inline-flex;
  align-items: center;
  gap: var(--space-xs-sm);
  height: 28px;
  padding: 0 var(--space-sm);
  border-radius: var(--radius-sm);
  font-size: var(--text-sm);
  color: var(--text-muted);
}
.back:hover { background: var(--hover); color: var(--text); }
.icon-btn.danger:hover {
  color: var(--danger);
}
</style>
