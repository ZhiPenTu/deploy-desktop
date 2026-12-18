<template>
  <el-dialog
    :model-value="visible"
    :title="title"
    :width="width"
    :close-on-click-modal="!running"
    :close-on-press-escape="!running"
    :show-close="!running"
    align-center
    append-to-body
    class="task-progress-dialog"
    @update:model-value="handleVisibleChange"
  >
    <div class="dialog-body">
      <div v-if="running || showProgress" class="progress-section">
        <div class="progress-head">
          <span class="progress-label">
            <el-icon v-if="running" class="is-loading"><Loading /></el-icon>
            <span>{{ running ? '正在执行' : '执行进度' }}</span>
          </span>
          <span v-if="stageText" class="progress-stage">{{ stageText }}</span>
        </div>
        <el-progress
          :percentage="safePercent"
          :status="progressStatus"
          :stroke-width="8"
        />
        <div v-if="progressRows.length" class="progress-list">
          <div
            v-for="(item, index) in progressRows"
            :key="`${index}-${item.message || ''}`"
            class="progress-row"
          >
            <span v-if="item.percent !== undefined" class="progress-percent">{{ item.percent }}%</span>
            <span class="progress-text">{{ item.message }}</span>
          </div>
        </div>
      </div>

      <el-alert
        v-if="summary"
        :title="summary"
        :description="summaryDescription"
        :type="summaryType"
        :closable="false"
        show-icon
      />

      <slot />

      <div v-if="resultLog" class="log-section">
        <div class="log-head">
          <span>{{ logTitle }}</span>
        </div>
        <pre class="output-log">{{ resultLog }}</pre>
      </div>
    </div>

    <template #footer>
      <div class="dialog-footer">
        <slot name="footer" />
        <el-button :disabled="running" @click="close">
          {{ running ? '执行中...' : '关闭' }}
        </el-button>
      </div>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed } from 'vue';
import { Loading } from '@element-plus/icons-vue';

const props = defineProps({
  visible: { type: Boolean, default: false },
  title: { type: String, default: '执行进度' },
  width: { type: String, default: '640px' },
  running: { type: Boolean, default: false },
  showProgress: { type: Boolean, default: true },
  percent: { type: Number, default: 0 },
  status: { type: String, default: '' },
  stageText: { type: String, default: '' },
  summary: { type: String, default: '' },
  summaryDescription: { type: String, default: '' },
  summaryType: { type: String, default: 'info' },
  progressRows: { type: Array, default: () => [] },
  resultLog: { type: String, default: '' },
  logTitle: { type: String, default: '执行详情' }
});

const emit = defineEmits(['update:visible', 'close']);

const safePercent = computed(() => {
  const value = Number(props.percent) || 0;
  return Math.max(0, Math.min(100, Math.round(value)));
});

const progressStatus = computed(() => {
  if (props.status === 'success' || props.status === 'exception' || props.status === 'warning') {
    return props.status;
  }
  return undefined;
});

function handleVisibleChange(val) {
  if (props.running && !val) return;
  emit('update:visible', val);
  if (!val) emit('close');
}

function close() {
  if (props.running) return;
  emit('update:visible', false);
  emit('close');
}
</script>

<style scoped>
.dialog-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.progress-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.progress-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  font-size: 13px;
  font-weight: 600;
  color: var(--text-main);
}

.progress-label {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.progress-stage {
  font-size: 12px;
  font-weight: 400;
  color: var(--text-muted);
  text-align: right;
  overflow-wrap: anywhere;
}

.progress-list {
  display: flex;
  flex-direction: column;
  gap: 4px;
  max-height: 150px;
  overflow-y: auto;
  padding: 8px 10px;
  border-radius: var(--radius-sm);
  background: var(--panel-subtle);
  border: 1px solid var(--border-color);
  font-size: 12px;
  color: var(--text-secondary);
}

.progress-row {
  display: flex;
  gap: 10px;
  line-height: 1.5;
}

.progress-percent {
  width: 38px;
  flex-shrink: 0;
  text-align: right;
  color: var(--text-muted);
  font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
}

.progress-text {
  word-break: break-all;
}

.log-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.log-head {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text-secondary);
}

.output-log {
  margin: 0;
  padding: 12px 14px;
  border-radius: var(--radius-sm);
  background: #0f172a;
  color: #e2e8f0;
  font-size: 12px;
  line-height: 1.6;
  max-height: 260px;
  overflow-y: auto;
  white-space: pre-wrap;
  word-break: break-all;
  font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
}

.dialog-footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
}
</style>
