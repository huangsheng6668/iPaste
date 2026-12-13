<script setup lang="ts">
import { ref } from "vue";
import {
  Check,
  Contact,
  Copy,
  ExternalLink,
  Eye,
  EyeOff,
  FileText,
  FolderPlus,
  Link2,
  QrCode,
  ShieldAlert,
  Wifi,
} from "lucide-vue-next";
import { t } from "../../i18n";
import {
  extractNonWebScheme,
  formatQrShortLabel,
  isOpenableQrCode,
  qrKindI18nKey,
} from "../../stores/lib/qrDisplay";
import type { Category, QrCodeItem } from "../../types";

const NEW_CATEGORY_VALUE = "__new__";

const props = withDefaults(
  defineProps<{
    codes: QrCodeItem[];
    categories: Category[];
    copiedKey?: string | null;
    activeIndex?: number | null;
    isSavingToCategory?: boolean;
  }>(),
  {
    copiedKey: null,
    activeIndex: null,
    isSavingToCategory: false,
  },
);

const emit = defineEmits<{
  select: [index: number];
  copy: [code: QrCodeItem];
  copyPassword: [code: QrCodeItem];
  open: [code: QrCodeItem];
  saveToCategory: [categoryId: string, code: QrCodeItem];
  createCategory: [code: QrCodeItem];
}>();

const revealedWifiKeys = ref<Record<string, boolean>>({});

function isCodeCopied(code: QrCodeItem): boolean {
  return props.copiedKey === code.rawText;
}

function isWifiPasswordCopied(code: QrCodeItem): boolean {
  return props.copiedKey === `wifi-password:${code.rawText}`;
}

function isPasswordRevealed(code: QrCodeItem): boolean {
  return Boolean(revealedWifiKeys.value[code.rawText]);
}

function togglePasswordVisibility(code: QrCodeItem) {
  revealedWifiKeys.value = {
    ...revealedWifiKeys.value,
    [code.rawText]: !revealedWifiKeys.value[code.rawText],
  };
}

function copyButtonLabel(code: QrCodeItem): string {
  if (isCodeCopied(code)) return t("qr.copied");
  return code.kind === "url" ? t("qr.copyLink") : t("qr.copyContent");
}

function unsupportedSchemeLabel(code: QrCodeItem): string {
  return t("qr.unsupportedSchemeHint", {
    scheme: extractNonWebScheme(code.rawText) ?? "?",
  });
}

function onCategorySelect(event: Event, code: QrCodeItem) {
  const select = event.target as HTMLSelectElement | null;
  if (!select) return;
  const value = select.value;
  // 立即复位，避免再次选择同一分类时不触发 change
  select.value = "";
  if (!value) return;
  if (value === NEW_CATEGORY_VALUE) {
    emit("createCategory", code);
    return;
  }
  emit("saveToCategory", value, code);
}
</script>

<template>
  <section
    v-if="props.codes.length > 0"
    class="qr-panel"
    :class="{ 'qr-panel-multi': props.codes.length > 1 }"
    :aria-label="t('qr.panelTitle')"
  >
    <header
      v-if="props.codes.length > 1"
      class="qr-panel-header"
    >
      <QrCode
        :size="14"
        class="qr-panel-header-icon"
        aria-hidden="true"
      />
      <span class="qr-panel-title">{{ t("qr.panelTitle") }}</span>
      <span class="qr-panel-count">{{ props.codes.length }}</span>
    </header>

    <ul
      class="qr-list"
      role="list"
    >
      <li
        v-for="(code, index) in props.codes"
        :key="`${index}-${code.rawText}`"
        class="qr-item"
        :class="{
          'qr-item-selectable': props.codes.length > 1,
          'qr-item-active': props.activeIndex === index,
        }"
        @click="props.codes.length > 1 && emit('select', index)"
      >
        <div class="qr-item-main">
          <div class="qr-item-top">
            <span
              class="qr-kind-badge"
              :title="t(qrKindI18nKey(code.kind))"
            >
              <Link2
                v-if="code.kind === 'url'"
                :size="13"
                aria-hidden="true"
              />
              <ShieldAlert
                v-else-if="code.kind === 'otherScheme'"
                :size="13"
                aria-hidden="true"
              />
              <Wifi
                v-else-if="code.kind === 'wifi'"
                :size="13"
                aria-hidden="true"
              />
              <Contact
                v-else-if="code.kind === 'vCard'"
                :size="13"
                aria-hidden="true"
              />
              <FileText
                v-else
                :size="13"
                aria-hidden="true"
              />
              <span>{{ t(qrKindI18nKey(code.kind)) }}</span>
            </span>

            <span
              class="qr-short-label"
              :title="code.rawText"
            >
              {{ formatQrShortLabel(code) }}
            </span>
          </div>

          <p
            v-if="code.kind === 'url' && code.urlInfo"
            class="qr-raw-line"
            :title="code.urlInfo.normalizedUrl"
          >
            {{ code.urlInfo.normalizedUrl }}
          </p>

          <p
            v-else-if="code.kind === 'otherScheme'"
            class="qr-scheme-hint"
          >
            {{ unsupportedSchemeLabel(code) }}
          </p>

          <div
            v-else-if="code.kind === 'wifi' && code.wifiInfo"
            class="qr-wifi-details"
          >
            <span class="qr-wifi-field">
              <span class="qr-wifi-label">{{ t("qr.wifi.ssid") }}</span>
              <span class="qr-wifi-value">{{ code.wifiInfo.ssid }}</span>
            </span>
            <span
              v-if="code.wifiInfo.security"
              class="qr-wifi-field"
            >
              <span class="qr-wifi-label">{{ t("qr.wifi.security") }}</span>
              <span class="qr-wifi-value">{{ code.wifiInfo.security }}</span>
            </span>
            <span
              v-if="code.wifiInfo.password"
              class="qr-wifi-field qr-wifi-password-field"
            >
              <span class="qr-wifi-label">{{ t("qr.wifi.password") }}</span>
              <span class="qr-wifi-value qr-wifi-secret">
                {{ isPasswordRevealed(code) ? code.wifiInfo.password : "••••••••" }}
              </span>
              <button
                type="button"
                class="qr-icon-btn"
                :aria-label="isPasswordRevealed(code) ? t('qr.hidePassword') : t('qr.showPassword')"
                :title="isPasswordRevealed(code) ? t('qr.hidePassword') : t('qr.showPassword')"
                @click.stop="togglePasswordVisibility(code)"
              >
                <EyeOff
                  v-if="isPasswordRevealed(code)"
                  :size="13"
                  aria-hidden="true"
                />
                <Eye
                  v-else
                  :size="13"
                  aria-hidden="true"
                />
              </button>
              <button
                type="button"
                class="qr-btn qr-btn-subtle"
                :aria-label="t('qr.copyPassword')"
                @click.stop="emit('copyPassword', code)"
              >
                <Check
                  v-if="isWifiPasswordCopied(code)"
                  :size="12"
                  aria-hidden="true"
                />
                <Copy
                  v-else
                  :size="12"
                  aria-hidden="true"
                />
                <span>{{ isWifiPasswordCopied(code) ? t("qr.copied") : t("qr.copyPassword") }}</span>
              </button>
            </span>
          </div>

          <p
            v-else-if="code.rawText.trim() !== formatQrShortLabel(code)"
            class="qr-raw-line"
            :title="code.rawText"
          >
            {{ code.rawText }}
          </p>
        </div>

        <div
          class="qr-item-actions"
          @click.stop
        >
          <button
            v-if="isOpenableQrCode(code)"
            type="button"
            class="qr-btn qr-btn-primary"
            :aria-label="t('qr.openLink')"
            @click="emit('open', code)"
          >
            <ExternalLink
              :size="13"
              aria-hidden="true"
            />
            <span>{{ t("qr.openLink") }}</span>
          </button>

          <button
            type="button"
            class="qr-btn"
            :aria-label="copyButtonLabel(code)"
            @click="emit('copy', code)"
          >
            <Check
              v-if="isCodeCopied(code)"
              :size="13"
              aria-hidden="true"
            />
            <Copy
              v-else
              :size="13"
              aria-hidden="true"
            />
            <span>{{ copyButtonLabel(code) }}</span>
          </button>

          <label
            class="qr-btn qr-category-picker"
            :class="{ 'qr-btn-disabled': props.isSavingToCategory }"
          >
            <FolderPlus
              :size="13"
              aria-hidden="true"
            />
            <span>{{ t("qr.saveToCategory") }}</span>
            <select
              class="qr-category-select"
              :aria-label="t('qr.saveToCategory')"
              :disabled="props.isSavingToCategory"
              @change="onCategorySelect($event, code)"
            >
              <option
                value=""
                disabled
                selected
                hidden
              >{{ t("qr.saveToCategory") }}</option>
              <option
                v-for="category in props.categories"
                :key="category.id"
                :value="category.id"
              >
                {{ category.name }}
              </option>
              <option :value="NEW_CATEGORY_VALUE">+ {{ t("category.newCategory") }}</option>
            </select>
          </label>
        </div>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.qr-panel {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 10px;
  border-radius: var(--r-lg);
  border: 1px solid var(--border-soft);
  background: var(--surface);
  box-shadow: var(--shadow-pop);
}

.qr-panel-header {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  font-weight: 600;
  color: var(--text-2);
}

.qr-panel-header-icon {
  color: var(--accent);
  flex-shrink: 0;
}

.qr-panel-title {
  line-height: 1.2;
}

.qr-panel-count {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 18px;
  height: 18px;
  padding: 0 5px;
  border-radius: var(--r-md);
  font-size: 11px;
  font-weight: 600;
  color: var(--accent);
  background: var(--accent-soft);
}

.qr-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin: 0;
  padding: 0;
  list-style: none;
}

.qr-item {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 8px 12px;
  padding: 4px 6px;
  border-radius: var(--r-md);
  border: 1px solid transparent;
  transition:
    background-color var(--dur-fast) ease,
    border-color var(--dur-fast) ease;
}

.qr-item-selectable {
  cursor: pointer;
}

.qr-item-selectable:hover {
  background: var(--surface-hover);
}

.qr-item-active {
  border-color: var(--accent);
  background: var(--accent-soft);
}

.qr-item-main {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  flex: 1 1 200px;
}

.qr-item-top {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.qr-kind-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: var(--r-md);
  font-size: 11px;
  font-weight: 500;
  color: var(--accent);
  background: var(--accent-soft);
}

.qr-short-label {
  font-size: 13px;
  font-weight: 600;
  color: var(--text-1);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.qr-raw-line {
  margin: 0;
  font-size: 12px;
  color: var(--text-2);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  user-select: text;
}

.qr-scheme-hint {
  margin: 0;
  font-size: 12px;
  color: var(--warning-text);
}

.qr-wifi-details {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px 12px;
  font-size: 12px;
}

.qr-wifi-field {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.qr-wifi-label {
  color: var(--text-3);
}

.qr-wifi-value {
  color: var(--text-1);
  user-select: text;
}

.qr-wifi-secret {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}

.qr-wifi-password-field {
  gap: 5px;
}

.qr-item-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}

.qr-btn {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 28px;
  padding: 0 9px;
  border-radius: var(--r-md);
  border: 1px solid var(--border);
  background: var(--surface);
  color: var(--text-1);
  font-size: 12px;
  font-weight: 500;
  line-height: 1;
  cursor: pointer;
  white-space: nowrap;
  transition:
    background-color var(--dur-fast) ease,
    border-color var(--dur-fast) ease,
    color var(--dur-fast) ease;
}

.qr-btn:hover {
  background: var(--surface-hover);
}

.qr-btn:focus-visible,
.qr-category-picker:has(.qr-category-select:focus-visible) {
  outline: none;
  box-shadow: 0 0 0 3px var(--focus-ring);
  border-color: var(--accent);
}

.qr-btn-primary {
  border-color: transparent;
  background: var(--accent-fill);
  color: var(--on-accent-fill);
}

.qr-btn-primary:hover {
  background: var(--accent-fill);
  border-color: transparent;
  color: var(--on-accent-fill);
  filter: brightness(1.06);
}

.qr-btn-subtle {
  height: 22px;
  padding: 0 6px;
  font-size: 11px;
}

.qr-btn-disabled {
  opacity: 0.55;
  pointer-events: none;
}

.qr-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: var(--r-md);
  background: transparent;
  color: var(--text-2);
  cursor: pointer;
  transition: background-color var(--dur-fast) ease;
}

.qr-icon-btn:hover {
  background: var(--surface-hover);
}

.qr-icon-btn:focus-visible {
  outline: none;
  box-shadow: 0 0 0 3px var(--focus-ring);
}

.qr-category-picker {
  overflow: hidden;
}

.qr-category-select {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  opacity: 0;
  cursor: pointer;
}

@media (prefers-reduced-motion: reduce) {
  .qr-item,
  .qr-btn,
  .qr-icon-btn {
    transition: none;
  }
}
</style>
