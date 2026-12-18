<template>
  <div class="usb-read">
    <div class="card-surface usb-card">
      <div class="card-title-bar">
        <div>
          <h3>介质内容</h3>
          <span class="hint">共 {{ entries.length }} 项，读取前会自动校验文件完整性</span>
        </div>
        <div class="read-actions">
          <el-button
            v-if="importableEntries.length"
            type="primary"
            plain
            :disabled="!desktopAvailable || busy"
            :loading="batchImporting"
            @click="importAllOfflineEntries"
          >
            一键导入镜像与环境包（{{ importableEntries.length }}）
          </el-button>
          <el-button :loading="loading" :disabled="busy" @click="emit('refresh')">
            <el-icon><Refresh /></el-icon>
            <span>刷新介质</span>
          </el-button>
        </div>
      </div>

      <el-table v-if="entries.length" :data="entries" row-key="id" size="small" class="usb-table">
        <el-table-column label="类型" width="90">
          <template #default="{ row }">
            <el-tag size="small" effect="plain" :type="kindTagType(row.kind)">
              {{ kindLabel(row.kind) }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="名称" min-width="240">
          <template #default="{ row }">
            <div class="name-cell">
              <span>{{ entryName(row) }}</span>
              <code v-for="image in row.images" :key="image" class="ref-line">{{ image }}</code>
            </div>
          </template>
        </el-table-column>
        <el-table-column label="版本" width="150">
          <template #default="{ row }">
            <span v-if="row.version">{{ row.version }}</span>
            <span v-else class="muted-text">－</span>
          </template>
        </el-table-column>
        <el-table-column label="大小" width="110">
          <template #default="{ row }">{{ formatSize(row.sizeBytes) }}</template>
        </el-table-column>
        <el-table-column label="写入时间" width="170">
          <template #default="{ row }">{{ formatTime(row.addedAt) }}</template>
        </el-table-column>
        <el-table-column label="状态" min-width="180">
          <template #default="{ row }">
            <div class="status-cell">
              <el-tag v-if="row.present" size="small" type="success" effect="plain">可读取</el-tag>
              <el-tag v-else size="small" type="danger" effect="plain">不可读取</el-tag>
              <span v-if="row.issue" class="issue-text">{{ row.issue }}</span>
            </div>
          </template>
        </el-table-column>
        <el-table-column label="操作" width="150" align="right">
          <template #default="{ row }">
            <el-button
              v-if="row.kind === 'artifact'"
              size="small"
              type="primary"
              plain
              :disabled="!desktopAvailable || !row.present || busy"
              :loading="deployingId === row.id"
              @click="deploy(row)"
            >
              用于部署
            </el-button>
            <el-button
              v-else-if="row.kind === 'docker'"
              size="small"
              type="primary"
              plain
              :disabled="!desktopAvailable || !row.present || busy"
              :loading="importingId === row.id"
              @click="importImage(row)"
            >
              复制到环境包目录
            </el-button>
            <el-button
              v-else
              size="small"
              type="primary"
              plain
              :disabled="!desktopAvailable || !row.present || busy"
              :loading="importingId === row.id"
              @click="importImage(row)"
            >
              复制到镜像目录
            </el-button>
          </template>
        </el-table-column>
      </el-table>

      <div v-else-if="!loading && !error" class="empty-state">
        <span class="empty-title">介质中还没有可读取的内容</span>
        <span class="empty-hint">把原始交付包放到所选目录，或先在「写入 USB」中写入后再读取。</span>
      </div>
    </div>

    <div class="read-tip">
      <span>交付包会解压到本机并进入部署向导；镜像包会复制到离线镜像包目录；Docker 环境离线包会复制到环境包目录，可直接用于离线安装。</span>
    </div>

    <TaskProgressDialog
      v-model:visible="readDialogVisible"
      :title="busy ? '正在处理介质文件' : '执行结果'"
      :running="busy"
      :percent="progress?.percent ?? (busy || readDialogStatus === 'exception' ? 0 : 100)"
      :status="readDialogStatus"
      :stage-text="readStageText"
      :summary="busy ? '' : verifiedMessage"
      :summary-type="readSummaryType"
      :result-log="readFailureLog"
      log-title="失败详情"
    />
  </div>
</template>

<script setup>
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { ElMessage } from 'element-plus';
import { Refresh } from '@element-plus/icons-vue';
import TaskProgressDialog from '../../../shared/components/TaskProgressDialog.vue';
import {
  importUsbImage,
  prepareLocalArtifactBundle,
  verifyUsbEntry
} from '../../../api/tauri.js';
import { errorText } from '../../../shared/errors.js';
import { formatSize, formatTimestamp } from '../../../shared/format.js';

const props = defineProps({
  entries: { type: Array, default: () => [] },
  loading: { type: Boolean, default: false },
  error: { type: String, default: '' },
  mediaDir: { type: String, default: '' },
  desktopAvailable: { type: Boolean, default: false }
});

const emit = defineEmits(['refresh', 'deploy', 'imported', 'busy-change']);

const deployingId = ref('');
const importingId = ref('');
const batchImporting = ref(false);
const readDialogVisible = ref(false);
const readSummaryType = ref('info');
const readFailureLog = ref('');
const progress = ref(null);
const verifiedMessage = ref('');
let disposed = false;

onBeforeUnmount(() => {
  disposed = true;
});

const readStageText = computed(() => {
  if (!progress.value) return '';
  return progress.value.label
    ? `${progress.value.message}：${progress.value.label}`
    : progress.value.message;
});
const readDialogStatus = computed(() => {
  if (busy.value) return '';
  if (readSummaryType.value === 'error') return 'exception';
  if (readSummaryType.value === 'warning') return 'warning';
  return 'success';
});

const importableEntries = computed(() =>
  props.entries.filter((entry) => entry.present && (entry.kind === 'image' || entry.kind === 'docker'))
);
const busy = computed(() => Boolean(deployingId.value || importingId.value || batchImporting.value));

watch(busy, (value) => emit('busy-change', value), { flush: 'sync' });

function kindLabel(kind) {
  if (kind === 'artifact') return '交付包';
  if (kind === 'docker') return '环境包';
  return '镜像包';
}

function kindTagType(kind) {
  if (kind === 'artifact') return 'primary';
  if (kind === 'docker') return 'success';
  return 'info';
}

function entryName(row) {
  if (row?.kind === 'artifact') return row.product || row.label;
  return row?.displayName || row?.label || '';
}

function formatTime(value) {
  if (!value) return '－';
  const parsed = Date.parse(value);
  return Number.isNaN(parsed) ? '－' : formatTimestamp(parsed);
}

async function deploy(row) {
  if (busy.value) return;
  deployingId.value = row.id;
  readDialogVisible.value = true;
  readSummaryType.value = 'info';
  readFailureLog.value = '';
  const name = entryName(row);
  progress.value = { percent: 0, message: '正在校验交付包', label: name };
  verifiedMessage.value = '';
  try {
    const check = await verifyUsbEntry(props.mediaDir, row.id);
    if (!check.valid) {
      readSummaryType.value = 'error';
      verifiedMessage.value = check.message;
      ElMessage.error(check.message);
      return;
    }
    if (!check.filePath) throw new Error('找不到所选交付包，请刷新介质后重新选择。');
    progress.value = { percent: 40, message: '正在解压交付包', label: name };
    const bundle = await prepareLocalArtifactBundle(check.filePath);
    if (row.version && bundle.version !== row.version) {
      throw new Error('交付包版本已变化，请刷新介质后重新选择。');
    }
    progress.value = { percent: 100, message: '已准备交付包', label: name };
    readDialogVisible.value = false;
    emit('deploy', {
      dir: bundle.dir,
      version: bundle.version || row.version,
      label: name
    });
  } catch (deployError) {
    readSummaryType.value = 'error';
    verifiedMessage.value = errorText(deployError);
    ElMessage.error(verifiedMessage.value);
  } finally {
    deployingId.value = '';
    progress.value = null;
  }
}

async function importImage(row) {
  if (busy.value) return;
  importingId.value = row.id;
  readDialogVisible.value = true;
  readSummaryType.value = 'info';
  readFailureLog.value = '';
  const kindText = row.kind === 'docker' ? '环境包' : '镜像包';
  progress.value = { percent: 0, message: `正在校验${kindText}`, label: row.label };
  verifiedMessage.value = '';
  try {
    const result = await importUsbImage(props.mediaDir, row.id, (payload) => {
      progress.value = {
        percent: Number(payload?.percent) || 0,
        message: payload?.message || `正在复制${kindText}`,
        label: row.label
      };
    });
    readSummaryType.value = 'success';
    verifiedMessage.value = `${result.message}：${result.path}`;
    emit('imported');
    ElMessage.success(result.message);
  } catch (importError) {
    readSummaryType.value = 'error';
    verifiedMessage.value = errorText(importError);
    ElMessage.error(verifiedMessage.value);
  } finally {
    importingId.value = '';
    progress.value = null;
  }
}

async function importAllOfflineEntries() {
  if (busy.value || !importableEntries.value.length) return;
  const targets = [...importableEntries.value];
  batchImporting.value = true;
  readDialogVisible.value = true;
  readSummaryType.value = 'info';
  readFailureLog.value = '';
  verifiedMessage.value = '';
  let succeeded = 0;
  let failed = 0;
  const errors = [];
  try {
    for (let index = 0; index < targets.length; index += 1) {
      if (disposed) break;
      const row = targets[index];
      importingId.value = row.id;
      const basePercent = Math.round((index / targets.length) * 100);
      progress.value = {
        percent: basePercent,
        message: `正在导入（${index + 1} / ${targets.length}）`,
        label: row.displayName || row.label
      };
      try {
        await importUsbImage(props.mediaDir, row.id, (payload) => {
          if (disposed) return;
          const itemPercent = Number(payload?.percent) || 0;
          progress.value = {
            percent: Math.min(99, Math.round(((index + itemPercent / 100) / targets.length) * 100)),
            message: `${payload?.message || '正在复制'}（${index + 1} / ${targets.length}）`,
            label: row.displayName || row.label
          };
        });
        succeeded += 1;
      } catch (importError) {
        failed += 1;
        errors.push(`${row.displayName || row.label}：${errorText(importError)}`);
      }
    }
    if (disposed) return;
    if (succeeded > 0) emit('imported');
    if (failed === 0) {
      readSummaryType.value = 'success';
      verifiedMessage.value = `已将 ${succeeded} 个离线包导入本机目录。`;
      ElMessage.success(`已导入 ${succeeded} 个离线包`);
    } else {
      readSummaryType.value = succeeded > 0 ? 'warning' : 'error';
      verifiedMessage.value = `已导入 ${succeeded} 个，失败 ${failed} 个`;
      readFailureLog.value = errors.join('\n');
      ElMessage.warning(`已导入 ${succeeded} 个，${failed} 个未能完成`);
    }
  } finally {
    if (!disposed) {
      importingId.value = '';
      batchImporting.value = false;
      progress.value = null;
    }
  }
}
</script>

<style scoped>
.usb-read {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.usb-card {
  padding: 18px 20px;
}

.read-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.read-actions :deep(.el-button + .el-button) {
  margin-left: 0;
}

.usb-table {
  margin-top: 4px;
}

.name-cell {
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.ref-line {
  font-size: 11.5px;
}

.status-cell {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.issue-text {
  font-size: 11.5px;
  color: var(--text-muted);
}

.read-progress {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-bottom: 12px;
}

.progress-text {
  font-size: 12px;
  color: var(--text-muted);
}

.read-tip {
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-muted);
}

.empty-state {
  margin-top: 8px;
}

@media (max-width: 760px) {
  .usb-card {
    padding: 16px;
  }
}
</style>
