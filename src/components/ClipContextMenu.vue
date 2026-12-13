<script setup lang="ts">
import {
  ChevronRight,
  ClipboardCopy,
  CornerDownLeft,
  ExternalLink,
  FolderInput,
  FolderPlus,
  KeyRound,
  Maximize2,
  MonitorSmartphone,
  Pencil,
  Plus,
  QrCode,
  Send,
  Trash2,
} from "lucide-vue-next";
import { computed, nextTick, ref, watch, type Ref } from "vue";
import { t } from "../i18n";
import { categoryDisplayName } from "../lib/format";
import { fingerprintOf, type SendTarget } from "../lib/deviceDisplay";
import { getPrimaryQrCode, isOpenableQrCode } from "../stores/lib/qrDisplay";
import type { Category, ClipViewItem, QrCodeItem } from "../types";

const props = defineProps<{
  contextMenu: { item: ClipViewItem; index: number; x: number; y: number };
  categories: Category[];
  deleteLabel: string;
  deleteConfirming: boolean;
  showMoveSubmenu: boolean;
  sendTargets: SendTarget[];
  showSendSubmenu: boolean;
  qrCodes?: QrCodeItem[];
  showQrSaveSubmenu?: boolean;
}>();

const emit = defineEmits<{
  paste: [];
  copy: [];
  rename: [];
  "move-to": [categoryId: string];
  "create-category": [];
  delete: [];
  "open-move-submenu": [];
  "schedule-close-move-submenu": [];
  "send-clip": [targetId: string];
  "open-send-submenu": [];
  "schedule-close-send-submenu": [];
  "copy-qr": [code: QrCodeItem];
  "copy-qr-password": [code: QrCodeItem];
  "open-qr-url": [code: QrCodeItem];
  "save-qr-to-category": [categoryId: string, code: QrCodeItem];
  "create-category-with-qr": [code: QrCodeItem];
  "view-all-qr": [];
  "open-qr-save-submenu": [];
  "schedule-close-qr-save-submenu": [];
  "reset-pending-delete": [];
}>();

const contextMenuElement = ref<HTMLElement | null>(null);
const moveSubmenuBranchElement = ref<HTMLElement | null>(null);
const moveSubmenuElement = ref<HTMLElement | null>(null);
const sendSubmenuBranchElement = ref<HTMLElement | null>(null);
const sendSubmenuElement = ref<HTMLElement | null>(null);
const qrSaveSubmenuBranchElement = ref<HTMLElement | null>(null);
const qrSaveSubmenuElement = ref<HTMLElement | null>(null);
const submenuAlignLeft = ref(false);
const submenuOffsetTop = ref(0);
const sendSubmenuAlignLeft = ref(false);
const sendSubmenuOffsetTop = ref(0);
const qrSaveSubmenuAlignLeft = ref(false);
const qrSaveSubmenuOffsetTop = ref(0);
const menuPosition = ref({ x: 0, y: 0 });

const qrCount = computed(() => props.qrCodes?.length ?? 0);
const primaryQrCode = computed(() => getPrimaryQrCode(props.qrCodes ?? []));
const canOpenPrimaryQr = computed(() => Boolean(primaryQrCode.value && isOpenableQrCode(primaryQrCode.value)));
const hasPrimaryWifiPassword = computed(() =>
  Boolean(primaryQrCode.value?.kind === "wifi" && primaryQrCode.value.wifiInfo?.password),
);

watch(
  () => props.contextMenu,
  (menu) => {
    if (!menu) return;
    menuPosition.value = { x: menu.x, y: menu.y };
    void nextTick(positionContextMenu);
  },
  { immediate: true },
);

watch(
  () => props.showMoveSubmenu,
  (open) => {
    if (open) {
      void nextTick(positionMoveSubmenu);
    } else {
      submenuOffsetTop.value = 0;
    }
  },
);

watch(
  () => props.showSendSubmenu,
  (open) => {
    if (open) {
      void nextTick(positionSendSubmenu);
    } else {
      sendSubmenuOffsetTop.value = 0;
    }
  },
);

watch(
  () => props.showQrSaveSubmenu,
  (open) => {
    if (open) {
      void nextTick(positionQrSaveSubmenu);
    } else {
      qrSaveSubmenuOffsetTop.value = 0;
    }
  },
);

watch(qrCount, () => {
  void nextTick(positionContextMenu);
});

function positionContextMenu() {
  if (!props.contextMenu || !contextMenuElement.value) return;

  const rect = contextMenuElement.value.getBoundingClientRect();
  const padding = 8;
  const maxX = Math.max(padding, window.innerWidth - rect.width - padding);
  const maxY = Math.max(padding, window.innerHeight - rect.height - padding);
  menuPosition.value = {
    x: clamp(menuPosition.value.x, padding, maxX),
    y: clamp(menuPosition.value.y, padding, maxY),
  };
  positionMoveSubmenu();
  positionSendSubmenu();
  positionQrSaveSubmenu();
}

function positionSubmenu(
  branchElement: HTMLElement | null,
  submenuElement: HTMLElement | null,
  alignLeft: Ref<boolean>,
  offsetTop: Ref<number>,
) {
  if (!branchElement || !submenuElement) return;

  const branchRect = branchElement.getBoundingClientRect();
  const submenuRect = submenuElement.getBoundingClientRect();
  const padding = 8;
  const maxY = Math.max(padding, window.innerHeight - submenuRect.height - padding);

  alignLeft.value = branchRect.right + submenuRect.width + padding > window.innerWidth
    && branchRect.left - submenuRect.width - padding >= padding;
  offsetTop.value = clamp(branchRect.top, padding, maxY) - branchRect.top;
}

function positionMoveSubmenu() {
  positionSubmenu(moveSubmenuBranchElement.value, moveSubmenuElement.value, submenuAlignLeft, submenuOffsetTop);
}

function positionSendSubmenu() {
  positionSubmenu(sendSubmenuBranchElement.value, sendSubmenuElement.value, sendSubmenuAlignLeft, sendSubmenuOffsetTop);
}

function positionQrSaveSubmenu() {
  positionSubmenu(
    qrSaveSubmenuBranchElement.value,
    qrSaveSubmenuElement.value,
    qrSaveSubmenuAlignLeft,
    qrSaveSubmenuOffsetTop,
  );
}

function clamp(value: number, min: number, max: number) {
  return Math.min(Math.max(value, min), max);
}
</script>

<template>
  <div
    ref="contextMenuElement"
    class="clip-context-menu"
    :style="{ left: `${menuPosition.x}px`, top: `${menuPosition.y}px` }"
    role="menu"
    @click.stop
    @contextmenu.prevent.stop
    @mouseleave="emit('reset-pending-delete')"
  >
    <button
      type="button"
      class="context-menu-item context-menu-item-strong"
      tabindex="-1"
      role="menuitem"
      @click="emit('paste')"
    >
      <CornerDownLeft class="size-4" />
      <span>{{ t("common.paste") }}</span>
    </button>
    <button
      type="button"
      class="context-menu-item"
      tabindex="-1"
      role="menuitem"
      @click="emit('copy')"
    >
      <ClipboardCopy class="size-4" />
      <span>{{ t("common.copy") }}</span>
    </button>
    <template v-if="primaryQrCode">
      <div class="context-menu-separator" />
      <button
        type="button"
        class="context-menu-item"
        tabindex="-1"
        role="menuitem"
        @click="emit('copy-qr', primaryQrCode)"
      >
        <QrCode class="size-4 shrink-0 text-[var(--accent)]" />
        <span class="min-w-0 flex-1 truncate">
          {{ canOpenPrimaryQr ? t("qr.contextCopyLink") : t("qr.contextCopyContent") }}
        </span>
      </button>
      <button
        v-if="canOpenPrimaryQr"
        type="button"
        class="context-menu-item"
        tabindex="-1"
        role="menuitem"
        @click="emit('open-qr-url', primaryQrCode)"
      >
        <ExternalLink class="size-4 shrink-0" />
        <span class="min-w-0 flex-1 truncate">{{ t("qr.contextOpenLink") }}</span>
      </button>
      <button
        v-if="hasPrimaryWifiPassword"
        type="button"
        class="context-menu-item"
        tabindex="-1"
        role="menuitem"
        @click="emit('copy-qr-password', primaryQrCode)"
      >
        <KeyRound class="size-4 shrink-0" />
        <span class="min-w-0 flex-1 truncate">{{ t("qr.copyPassword") }}</span>
      </button>
      <div
        ref="qrSaveSubmenuBranchElement"
        class="context-menu-branch"
        :class="{ 'context-menu-branch-left': qrSaveSubmenuAlignLeft }"
        @mouseenter="emit('open-qr-save-submenu')"
        @mouseleave="emit('schedule-close-qr-save-submenu')"
      >
        <button
          type="button"
          class="context-menu-item"
          tabindex="-1"
          role="menuitem"
          @click.stop="emit('open-qr-save-submenu')"
        >
          <FolderPlus class="size-4 shrink-0" />
          <span class="min-w-0 flex-1 truncate">{{ t("qr.contextSaveToCategory") }}</span>
          <ChevronRight class="ml-auto size-4 shrink-0 text-[var(--text-faint)]" />
        </button>
        <div
          v-if="showQrSaveSubmenu"
          ref="qrSaveSubmenuElement"
          class="clip-context-submenu"
          :class="{ 'clip-context-submenu-left': qrSaveSubmenuAlignLeft }"
          :style="{ top: `${qrSaveSubmenuOffsetTop}px` }"
          @mouseenter="emit('open-qr-save-submenu')"
          @mouseleave="emit('schedule-close-qr-save-submenu')"
        >
          <button
            v-for="category in categories"
            :key="category.id"
            type="button"
            class="context-menu-item"
            tabindex="-1"
            role="menuitem"
            @click="emit('save-qr-to-category', category.id, primaryQrCode)"
          >
            <span
              class="size-2 shrink-0 rounded-full"
              :style="{ backgroundColor: category.color }"
            />
            <span class="min-w-0 flex-1 truncate">{{ categoryDisplayName(category.name) }}</span>
          </button>
          <div
            v-if="categories.length"
            class="context-menu-separator"
          />
          <button
            type="button"
            class="context-menu-item"
            tabindex="-1"
            role="menuitem"
            @click="emit('create-category-with-qr', primaryQrCode)"
          >
            <Plus class="size-4 shrink-0" />
            <span>{{ t("context.createCategory") }}</span>
          </button>
        </div>
      </div>
      <button
        v-if="qrCount > 1"
        type="button"
        class="context-menu-item"
        tabindex="-1"
        role="menuitem"
        @click="emit('view-all-qr')"
      >
        <Maximize2 class="size-4 shrink-0" />
        <span class="min-w-0 flex-1 truncate">{{ t("qr.contextViewAll", { count: qrCount }) }}</span>
      </button>
    </template>
    <div class="context-menu-separator" />
    <button
      type="button"
      class="context-menu-item"
      tabindex="-1"
      role="menuitem"
      @click="emit('rename')"
    >
      <Pencil class="size-4" />
      <span>{{ t("common.rename") }}</span>
    </button>
    <div
      ref="moveSubmenuBranchElement"
      class="context-menu-branch"
      :class="{ 'context-menu-branch-left': submenuAlignLeft }"
      @mouseenter="emit('open-move-submenu')"
      @mouseleave="emit('schedule-close-move-submenu')"
    >
      <button
        type="button"
        class="context-menu-item"
        tabindex="-1"
        role="menuitem"
        @click.stop="emit('open-move-submenu')"
      >
        <FolderInput class="size-4" />
        <span>{{ t("context.moveTo") }}</span>
        <ChevronRight class="ml-auto size-4 text-[var(--text-faint)]" />
      </button>
      <div
        v-if="showMoveSubmenu"
        ref="moveSubmenuElement"
        class="clip-context-submenu"
        :class="{ 'clip-context-submenu-left': submenuAlignLeft }"
        :style="{ top: `${submenuOffsetTop}px` }"
        @mouseenter="emit('open-move-submenu')"
        @mouseleave="emit('schedule-close-move-submenu')"
      >
        <button
          v-for="category in categories"
          :key="category.id"
          type="button"
          class="context-menu-item"
          tabindex="-1"
          role="menuitem"
          @click="emit('move-to', category.id)"
        >
          <span
            class="size-2 rounded-full"
            :style="{ backgroundColor: category.color }"
          />
          <span class="min-w-0 flex-1 truncate">{{ categoryDisplayName(category.name) }}</span>
        </button>
        <div
          v-if="categories.length"
          class="context-menu-separator"
        />
        <button
          type="button"
          class="context-menu-item"
          tabindex="-1"
          role="menuitem"
          @click="emit('create-category')"
        >
          <Plus class="size-4" />
          <span>{{ t("context.createCategory") }}</span>
        </button>
      </div>
    </div>
    <div
      ref="sendSubmenuBranchElement"
      class="context-menu-branch"
      :class="{ 'context-menu-branch-left': sendSubmenuAlignLeft }"
      @mouseenter="emit('open-send-submenu')"
      @mouseleave="emit('schedule-close-send-submenu')"
    >
      <button
        type="button"
        class="context-menu-item"
        tabindex="-1"
        role="menuitem"
        @click.stop="emit('open-send-submenu')"
      >
        <Send class="size-4" />
        <span>{{ t("deviceSync.sendTo.title") }}</span>
        <ChevronRight class="ml-auto size-4 text-[var(--text-faint)]" />
      </button>
      <div
        v-if="showSendSubmenu"
        ref="sendSubmenuElement"
        class="clip-context-submenu"
        :class="{ 'clip-context-submenu-left': sendSubmenuAlignLeft }"
        :style="{ top: `${sendSubmenuOffsetTop}px` }"
        @mouseenter="emit('open-send-submenu')"
        @mouseleave="emit('schedule-close-send-submenu')"
      >
        <template v-if="sendTargets.length > 1">
          <button
            v-for="target in sendTargets"
            :key="target.id"
            type="button"
            class="context-menu-item"
            tabindex="-1"
            role="menuitem"
            @click="emit('send-clip', target.id)"
          >
            <Send
              v-if="target.isAll"
              class="size-4 shrink-0"
            />
            <MonitorSmartphone
              v-else
              class="size-4 shrink-0"
            />
            <span class="min-w-0 flex-1 truncate">
              {{ target.isAll ? t("deviceSync.sendTo.all") : (target.name ?? fingerprintOf(target.id)) }}
            </span>
            <span
              v-if="!target.isAll && target.name"
              class="font-mono text-xs text-[var(--text-3)]"
            >{{ fingerprintOf(target.id) }}</span>
          </button>
        </template>
        <div
          v-else
          class="context-menu-label"
        >
          {{ t("deviceSync.sendTo.none") }}
        </div>
      </div>
    </div>
    <div class="context-menu-separator" />
    <button
      type="button"
      class="context-menu-item context-menu-item-danger"
      :class="{ 'context-menu-item-confirm': deleteConfirming }"
      tabindex="-1"
      role="menuitem"
      @click="emit('delete')"
      @mouseleave="emit('reset-pending-delete')"
    >
      <Trash2 class="size-4" />
      <span>{{ deleteLabel }}</span>
    </button>
  </div>
</template>
