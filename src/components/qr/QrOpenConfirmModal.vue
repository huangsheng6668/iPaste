<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { AlertTriangle, ExternalLink } from "lucide-vue-next";
import { t } from "../../i18n";
import { qrWarningI18nKey } from "../../stores/lib/qrDisplay";
import type { QrCodeItem } from "../../types";

const props = defineProps<{
  code: QrCodeItem | null;
}>();

const emit = defineEmits<{
  confirm: [];
  cancel: [];
}>();

const cancelButtonRef = ref<HTMLButtonElement | null>(null);

const urlInfo = computed(() => props.code?.urlInfo ?? null);
const isOpen = computed(() => urlInfo.value !== null);
const hasWarnings = computed(() => (urlInfo.value?.warnings.length ?? 0) > 0);

function handleWindowKeydown(event: KeyboardEvent) {
  if (event.key !== "Escape") return;
  event.preventDefault();
  event.stopPropagation();
  emit("cancel");
}

watch(
  isOpen,
  async (open) => {
    if (open) {
      window.addEventListener("keydown", handleWindowKeydown);
      await nextTick();
      // 安全默认：弹窗打开时焦点落在「取消」按钮上
      cancelButtonRef.value?.focus();
    } else {
      window.removeEventListener("keydown", handleWindowKeydown);
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  window.removeEventListener("keydown", handleWindowKeydown);
});
</script>

<template>
  <div
    v-if="urlInfo"
    class="viewer-close-backdrop"
    role="dialog"
    aria-modal="true"
    :aria-label="t('qr.confirmTitle')"
    @click.self="emit('cancel')"
  >
    <div class="viewer-close-dialog qr-confirm-dialog">
      <div class="qr-confirm-header">
        <AlertTriangle
          v-if="hasWarnings"
          :size="18"
          class="qr-confirm-icon qr-confirm-icon-warning"
          aria-hidden="true"
        />
        <ExternalLink
          v-else
          :size="18"
          class="qr-confirm-icon qr-confirm-icon-accent"
          aria-hidden="true"
        />
        <h3 class="qr-confirm-title">
          {{ t("qr.confirmTitle") }}
        </h3>
      </div>

      <dl class="qr-confirm-meta">
        <div class="qr-confirm-row">
          <dt class="qr-confirm-label">
            {{ t("qr.confirmHostLabel") }}
          </dt>
          <dd class="qr-confirm-value qr-confirm-host-line">
            <span
              class="qr-scheme-tag"
              :class="{ 'qr-scheme-tag-http': urlInfo.scheme === 'http' }"
            >
              {{ urlInfo.scheme }}://
            </span>
            <strong class="qr-host-text">{{ urlInfo.host }}</strong>
          </dd>
        </div>

        <div
          v-if="urlInfo.fileName"
          class="qr-confirm-row"
        >
          <dt class="qr-confirm-label">
            {{ t("qr.confirmFileLabel") }}
          </dt>
          <dd class="qr-confirm-value qr-file-name">
            {{ urlInfo.fileName }}
          </dd>
        </div>

        <div class="qr-confirm-row">
          <dt class="qr-confirm-label">
            {{ t("qr.confirmFullUrlLabel") }}
          </dt>
          <dd class="qr-confirm-value">
            <code class="qr-full-url">{{ urlInfo.normalizedUrl }}</code>
          </dd>
        </div>
      </dl>

      <div
        v-if="hasWarnings"
        class="qr-warnings"
        role="alert"
      >
        <ul class="qr-warning-list">
          <li
            v-for="warning in urlInfo.warnings"
            :key="warning"
            class="qr-warning-item"
          >
            <AlertTriangle
              :size="14"
              class="qr-warning-item-icon"
              aria-hidden="true"
            />
            <span>{{ t(qrWarningI18nKey(warning)) }}</span>
          </li>
        </ul>
      </div>

      <div class="viewer-close-actions">
        <button
          ref="cancelButtonRef"
          type="button"
          class="viewer-action-button"
          @click="emit('cancel')"
        >
          {{ t("qr.confirmCancel") }}
        </button>
        <button
          type="button"
          class="viewer-action-button qr-confirm-open-btn"
          :class="{ 'qr-confirm-open-warning': hasWarnings }"
          @click="emit('confirm')"
        >
          <ExternalLink
            :size="14"
            aria-hidden="true"
          />
          <span>{{ t("qr.confirmOpen") }}</span>
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.qr-confirm-dialog {
  width: min(460px, calc(100vw - 32px));
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.qr-confirm-header {
  display: flex;
  align-items: center;
  gap: 8px;
}

.qr-confirm-icon {
  flex-shrink: 0;
}

.qr-confirm-icon-accent {
  color: var(--accent);
}

.qr-confirm-icon-warning {
  color: var(--warning);
}

.qr-confirm-title {
  margin: 0;
  font-size: 14px;
  font-weight: 600;
  line-height: 1.3;
}

.qr-confirm-meta {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin: 0;
}

.qr-confirm-row {
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.qr-confirm-label {
  font-size: 11px;
  font-weight: 500;
  color: var(--text-3);
}

.qr-confirm-value {
  margin: 0;
  font-size: 13px;
  user-select: text;
}

.qr-confirm-host-line {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 4px;
}

.qr-scheme-tag {
  padding: 1px 5px;
  border-radius: var(--r-md);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--accent);
  background: var(--accent-soft);
}

.qr-scheme-tag-http {
  color: var(--warning);
  background: var(--warning-soft);
}

.qr-host-text {
  font-weight: 700;
  word-break: break-all;
}

.qr-file-name {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  word-break: break-all;
}

.qr-full-url {
  display: block;
  padding: 6px 8px;
  border-radius: var(--r-md);
  border: 1px solid var(--border-soft);
  background: var(--surface-inset);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  line-height: 1.45;
  word-break: break-all;
  overflow-wrap: anywhere;
  user-select: text;
}

.qr-warnings {
  padding: 8px 10px;
  border-radius: var(--r-md);
  border: 1px solid var(--warning-border);
  background: var(--warning-soft);
  color: var(--warning-text);
}

.qr-warning-list {
  display: flex;
  flex-direction: column;
  gap: 5px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.qr-warning-item {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  font-size: 12px;
  line-height: 1.4;
}

.qr-warning-item-icon {
  flex-shrink: 0;
  margin-top: 2px;
}

.qr-confirm-open-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  border-color: transparent;
  background: var(--accent-fill);
  color: var(--on-accent-fill);
  transition:
    background-color var(--dur-fast) ease,
    border-color var(--dur-fast) ease;
}

.qr-confirm-open-btn:hover {
  background: var(--accent-fill);
  border-color: transparent;
  color: var(--on-accent-fill);
  filter: brightness(1.06);
}

.qr-confirm-open-warning {
  border-color: var(--warning-border);
  background: var(--warning-soft);
  color: var(--warning-text);
}

.qr-confirm-open-warning:hover {
  border-color: var(--warning);
  background: var(--warning-soft);
  color: var(--warning-text);
  filter: none;
}

.qr-confirm-open-btn:focus-visible {
  outline: none;
  box-shadow: 0 0 0 3px var(--focus-ring);
}

@media (prefers-reduced-motion: reduce) {
  .qr-confirm-open-btn {
    transition: none;
  }
}
</style>
