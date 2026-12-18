<template>
  <div class="usb-write">
    <div class="selection-row card-surface">
      <div class="selection-copy">
        <strong>选择要写入的内容</strong>
        <span class="selection-hint">
          已选择 {{ bundleSelection.length }} 个交付包、{{ packageSelection.length }} 个镜像包、{{ dockerSelection.length }} 个环境包
        </span>
      </div>
      <div class="selection-actions">
        <el-button
          :disabled="busy || !hasAnyLocalItems"
          @click="toggleSelectAll"
        >
          {{ allSelected ? '取消全选' : '全选全部' }}
        </el-button>
        <el-button
          :loading="bundlesLoading || packagesLoading || dockerBundlesLoading"
          :disabled="busy"
          @click="refreshSources"
        >
          <el-icon><Refresh /></el-icon>
          <span>刷新本机内容</span>
        </el-button>
        <el-button
          type="primary"
          :disabled="!canWrite"
          :loading="exporting"
          @click="writeSelected"
        >
          写入 USB
        </el-button>
      </div>
    </div>

    <el-alert
      v-if="scan && !scan.writable"
      title="所选目录不可写入"
      description="请确认 U 盘或移动硬盘已连接，且没有设置为只读。"
      type="warning"
      :closable="false"
      show-icon
    />

    <TaskProgressDialog
      v-model:visible="writeDialogVisible"
      :title="exporting ? '正在写入 USB' : '写入结果'"
      :running="exporting"
      :percent="progress?.percent ?? (exporting || writeDialogStatus === 'exception' ? 0 : 100)"
      :status="writeDialogStatus"
      :stage-text="writeStageText"
      :summary="exporting ? '' : writeSummary"
      :summary-type="writeSummaryType"
      :result-log="writeFailureLog"
      log-title="失败详情"
    />

    <div class="card-surface usb-card">
      <div class="card-title-bar">
        <h3>本机交付包</h3>
        <span class="hint">从制品源下载的原始交付包，共 {{ localBundles.length }} 个</span>
      </div>

      <el-alert v-if="bundlesError" :title="bundlesError" type="warning" :closable="false" show-icon />

      <el-table
        v-if="localBundles.length"
        ref="bundleTableRef"
        :data="localBundles"
        row-key="archive"
        size="small"
        class="usb-table"
        @selection-change="(rows) => (bundleSelection = rows)"
      >
        <el-table-column type="selection" width="44" />
        <el-table-column label="名称" min-width="220">
          <template #default="{ row }">
            <span>{{ row.product || row.label }}</span>
          </template>
        </el-table-column>
        <el-table-column prop="version" label="版本" min-width="150" />
        <el-table-column label="提交" width="110">
          <template #default="{ row }">
            <span v-if="row.commit" class="mono-text">{{ row.commit }}</span>
            <span v-else class="muted-text">未记录</span>
          </template>
        </el-table-column>
        <el-table-column label="来源" min-width="140">
          <template #default="{ row }">
            <span :class="{ 'muted-text': !row.sourceName }">
              {{ row.sourceName || '本机下载' }}
            </span>
          </template>
        </el-table-column>
        <el-table-column label="大小" width="110">
          <template #default="{ row }">{{ formatSize(row.sizeBytes) }}</template>
        </el-table-column>
      </el-table>

      <div v-else-if="!bundlesLoading && !bundlesError" class="empty-state">
        <span class="empty-title">暂无可写入的交付包</span>
        <span class="empty-hint">在「制品与离线包」下载版本后，这里会显示可写入的原始交付包。</span>
      </div>
    </div>

    <div class="card-surface usb-card">
      <div class="card-title-bar">
        <h3>本机离线镜像包</h3>
        <span class="hint">从镜像列表导出的离线包，共 {{ packages.length }} 个</span>
      </div>

      <el-alert v-if="packagesError" :title="packagesError" type="warning" :closable="false" show-icon />

      <el-table
        v-if="packages.length"
        ref="packageTableRef"
        :data="packages"
        row-key="name"
        size="small"
        class="usb-table"
        @selection-change="(rows) => (packageSelection = rows)"
      >
        <el-table-column type="selection" width="44" />
        <el-table-column prop="name" label="离线包文件" min-width="260" />
        <el-table-column label="对应镜像" min-width="280">
          <template #default="{ row }">
            <template v-if="row.imageRefs && row.imageRefs.length">
              <code v-for="image in row.imageRefs" :key="image" class="ref-line">{{ image }}</code>
            </template>
            <span v-else class="muted-text">未记录对应镜像</span>
          </template>
        </el-table-column>
        <el-table-column label="大小" width="110">
          <template #default="{ row }">{{ formatSize(row.sizeBytes) }}</template>
        </el-table-column>
      </el-table>

      <div v-else-if="!packagesLoading && !packagesError" class="empty-state">
        <span class="empty-title">暂无可写入的离线镜像包</span>
        <span class="empty-hint">先在「镜像与离线包」中选择镜像并导出离线包，再回到这里写入 USB。</span>
        <el-button size="small" @click="emit('go-images')">前往镜像与离线包</el-button>
      </div>
    </div>

    <div class="card-surface usb-card">
      <div class="card-title-bar">
        <h3>本机 Docker 环境离线包</h3>
        <span class="hint">已下载到本地的 Docker 离线安装包，共 {{ localDockerBundles.length }} 个</span>
      </div>

      <el-alert v-if="dockerBundlesError" :title="dockerBundlesError" type="warning" :closable="false" show-icon />

      <el-table
        v-if="localDockerBundles.length"
        ref="dockerTableRef"
        :data="localDockerBundles"
        row-key="path"
        size="small"
        class="usb-table"
        @selection-change="(rows) => (dockerSelection = rows)"
      >
        <el-table-column type="selection" width="44" />
        <el-table-column prop="label" label="架构" min-width="160" />
        <el-table-column prop="fileName" label="离线包文件" min-width="260" />
        <el-table-column label="Docker 版本" width="120">
          <template #default="{ row }">
            <span v-if="row.version">{{ row.version }}</span>
            <span v-else class="muted-text">－</span>
          </template>
        </el-table-column>
        <el-table-column label="Compose" width="110">
          <template #default="{ row }">
            <span v-if="row.composeVersion">{{ row.composeVersion }}</span>
            <span v-else class="muted-text">－</span>
          </template>
        </el-table-column>
        <el-table-column label="大小" width="110">
          <template #default="{ row }">{{ formatSize(row.sizeBytes) }}</template>
        </el-table-column>
      </el-table>

      <div v-else-if="!dockerBundlesLoading && !dockerBundlesError" class="empty-state">
        <span class="empty-title">暂无可写入的 Docker 环境离线包</span>
        <span class="empty-hint">先在「系统环境与离线包」中下载对应架构的安装包，再回到这里写入 USB。</span>
        <el-button size="small" @click="emit('go-packages')">前往系统环境与离线包</el-button>
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, ref, watch } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import { Refresh } from '@element-plus/icons-vue';
import TaskProgressDialog from '../../../shared/components/TaskProgressDialog.vue';
import { exportUsbMedia } from '../../../api/tauri.js';
import { errorText } from '../../../shared/errors.js';
import { formatSize } from '../../../shared/format.js';

const props = defineProps({
  mediaDir: { type: String, default: '' },
  scan: { type: Object, default: null },
  localBundles: { type: Array, default: () => [] },
  bundlesLoading: { type: Boolean, default: false },
  bundlesError: { type: String, default: '' },
  offlineScan: { type: Object, default: null },
  packagesLoading: { type: Boolean, default: false },
  packagesError: { type: String, default: '' },
  localDockerBundles: { type: Array, default: () => [] },
  dockerBundlesLoading: { type: Boolean, default: false },
  dockerBundlesError: { type: String, default: '' },
  desktopAvailable: { type: Boolean, default: false }
});

const emit = defineEmits([
  'refresh-bundles',
  'refresh-packages',
  'refresh-docker-bundles',
  'exported',
  'go-images',
  'go-packages',
  'busy-change'
]);

const bundleTableRef = ref(null);
const packageTableRef = ref(null);
const dockerTableRef = ref(null);
const bundleSelection = ref([]);
const packageSelection = ref([]);
const dockerSelection = ref([]);
const exporting = ref(false);
const writeDialogVisible = ref(false);
const writeSummary = ref('');
const error = ref('');
const progress = ref(null);
const results = ref([]);

const packages = computed(() => props.offlineScan?.files || []);
const failedItems = computed(() => results.value.filter((item) => !item.success));
const writeStageText = computed(() => {
  if (!progress.value) return '';
  const { message, label, current, total } = progress.value;
  const labelPart = label ? `：${label}` : '';
  const countPart = total ? `（${current} / ${total}）` : '';
  return `${message}${labelPart}${countPart}`;
});
const writeDialogStatus = computed(() => {
  if (exporting.value) return '';
  if (error.value) return 'exception';
  if (failedItems.value.length) return 'warning';
  return 'success';
});
const writeSummaryType = computed(() => {
  if (error.value) return 'error';
  if (failedItems.value.length) return 'warning';
  return 'success';
});
const writeFailureLog = computed(() =>
  failedItems.value.map((item) => `${item.label}：${item.message}`).join('\n')
);
const busy = computed(() => exporting.value);
const totalLocalItems = computed(
  () => props.localBundles.length + packages.value.length + props.localDockerBundles.length
);
const totalSelectedItems = computed(
  () => bundleSelection.value.length + packageSelection.value.length + dockerSelection.value.length
);
const hasAnyLocalItems = computed(() => totalLocalItems.value > 0);
const allSelected = computed(
  () => totalLocalItems.value > 0 && totalSelectedItems.value === totalLocalItems.value
);
const canWrite = computed(
  () =>
    props.desktopAvailable &&
    !busy.value &&
    Boolean(props.scan?.writable) &&
    totalSelectedItems.value > 0
);

watch(busy, (value) => emit('busy-change', value), { flush: 'sync' });
watch(() => props.localBundles.length, (len) => { if (!len) bundleSelection.value = []; });
watch(() => packages.value.length, (len) => { if (!len) packageSelection.value = []; });
watch(() => props.localDockerBundles.length, (len) => { if (!len) dockerSelection.value = []; });

function refreshSources() {
  emit('refresh-bundles');
  emit('refresh-packages');
  emit('refresh-docker-bundles');
}

function toggleSelectAll() {
  if (allSelected.value) {
    bundleTableRef.value?.clearSelection();
    packageTableRef.value?.clearSelection();
    dockerTableRef.value?.clearSelection();
    return;
  }
  for (const row of props.localBundles) {
    bundleTableRef.value?.toggleRowSelection(row, true);
  }
  for (const row of packages.value) {
    packageTableRef.value?.toggleRowSelection(row, true);
  }
  for (const row of props.localDockerBundles) {
    dockerTableRef.value?.toggleRowSelection(row, true);
  }
}

function joinPath(directory, name) {
  const base = String(directory || '').replace(/[\\/]+$/, '');
  return base ? `${base}/${name}` : name;
}

async function writeSelected() {
  if (!canWrite.value) return;
  if (props.scan?.entries?.length) {
    try {
      await ElMessageBox.confirm(
        `将把选中的内容写入 ${props.scan.rootDir}。介质中的同名文件会被替换，其他内容保持不变。`,
        '写入 USB',
        {
          type: 'warning',
          confirmButtonText: '写入',
          cancelButtonText: '取消'
        }
      );
    } catch {
      return;
    }
  }
  exporting.value = true;
  writeDialogVisible.value = true;
  writeSummary.value = '';
  error.value = '';
  results.value = [];
  progress.value = { percent: 0, message: '正在准备写入', label: '', current: 0, total: 0 };
  try {
    const imageFiles = packageSelection.value.map((row) => ({
      path: joinPath(props.offlineScan?.offlineDir, row.name),
      images: row.imageRefs || []
    }));
    const result = await exportUsbMedia(
      props.mediaDir,
      bundleSelection.value.map((row) => row.archive),
      imageFiles,
      (payload) => {
        progress.value = {
          percent: Number(payload?.percent) || 0,
          message: payload?.message || '正在写入',
          label: payload?.label || '',
          current: Number(payload?.current) || 0,
          total: Number(payload?.total) || 0
        };
      },
      dockerSelection.value.map((row) => row.path)
    );
    results.value = result.items || [];
    emit('exported', result);
    bundleTableRef.value?.clearSelection();
    packageTableRef.value?.clearSelection();
    dockerTableRef.value?.clearSelection();
    bundleSelection.value = [];
    packageSelection.value = [];
    dockerSelection.value = [];
    if (result.failed) {
      writeSummary.value = `已写入 ${result.written} 项，${result.failed} 项未能完成`;
      ElMessage.warning(writeSummary.value);
    } else {
      writeSummary.value = `已写入 ${result.written} 项到 USB 介质`;
      ElMessage.success(writeSummary.value);
    }
  } catch (writeError) {
    error.value = errorText(writeError);
    writeSummary.value = error.value;
    ElMessage.error(error.value);
  } finally {
    exporting.value = false;
    progress.value = null;
  }
}
</script>

<style scoped>
.usb-write {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.selection-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding: 14px 18px;
  flex-wrap: wrap;
}

.selection-copy {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.selection-copy strong {
  font-size: 14px;
  color: var(--text-main);
}

.selection-hint {
  font-size: 12px;
  color: var(--text-muted);
}

.selection-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}

.selection-actions :deep(.el-button + .el-button) {
  margin-left: 0;
}

.usb-card {
  padding: 18px 20px;
}

.usb-table {
  margin-top: 4px;
}

.name-cell {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.name-cell .muted-text {
  font-size: 11.5px;
}

.ref-line {
  display: block;
  margin-bottom: 2px;
}

.ref-line:last-child {
  margin-bottom: 0;
}

.write-progress {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 14px 18px;
}

.progress-text {
  font-size: 12px;
  color: var(--text-muted);
}

.failure-list {
  margin: 6px 0 0;
  padding-left: 18px;
  font-size: 12px;
  line-height: 1.7;
}

.empty-state {
  margin-top: 8px;
}

@media (max-width: 760px) {
  .usb-card {
    padding: 16px;
  }

  .selection-row {
    align-items: flex-start;
  }
}
</style>
