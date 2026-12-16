<template>
  <div class="page-view">
    <div class="page-header">
      <div>
        <h2 class="page-title">Docker 环境离线包</h2>
        <p class="page-subtitle">
          提前下载 Docker 安装包。Linux 一体包可直接用于主机「一键安装」。默认只显示最新版本。
        </p>
      </div>
      <div class="header-actions">
        <el-checkbox v-model="latestOnly">仅显示最新版本</el-checkbox>
        <el-button :loading="loadingBundles" @click="loadBundles">重新获取</el-button>
      </div>
    </div>

    <el-alert
      v-if="bundleError"
      :title="bundleError"
      type="error"
      :closable="false"
      show-icon
    >
      <el-button size="small" @click="loadBundles">重试</el-button>
    </el-alert>
    <el-alert
      v-if="bundleWarnings.length"
      :title="bundleWarnings.join('；')"
      type="warning"
      :closable="false"
      show-icon
    />

    <div class="section-card card-surface">
      <div class="card-title-bar">
        <h3>Linux 一体安装包</h3>
        <div class="section-actions">
          <span class="hint">{{ bundleHint }}</span>
        </div>
      </div>
      <div v-if="bundleDir" class="dir-row">
        <span class="dir-label">保存目录</span>
        <code class="path-text">{{ bundleDir }}</code>
        <el-button size="small" @click="openDownloadDir(bundleDir)">打开文件位置</el-button>
        <el-button size="small" @click="emit('go-settings', 'images')">修改目录</el-button>
      </div>
      <el-table
        v-loading="loadingBundles"
        :data="bundlesToShow"
        size="small"
        :row-key="bundleRowKey"
        max-height="420"
        empty-text="暂无可用版本"
      >
        <el-table-column prop="label" label="架构" width="170" />
        <el-table-column prop="version" label="Docker 版本" width="130" />
        <el-table-column label="Compose" width="120">
          <template #default="{ row }">{{ row.composeVersion }}</template>
        </el-table-column>
        <el-table-column label="大小" width="110">
          <template #default="{ row }">
            {{ row.downloaded ? formatSize(row.sizeBytes) : '—' }}
          </template>
        </el-table-column>
        <el-table-column label="状态" width="100">
          <template #default="{ row }">
            <el-tag size="small" :type="row.downloaded ? 'success' : 'info'" effect="plain">
              {{ row.downloaded ? '已下载' : '可下载' }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="操作" width="130">
          <template #default="{ row }">
            <el-button
              size="small"
              :loading="downloadingKey === bundleKeyOf(row)"
              :disabled="row.downloaded && downloadingKey !== bundleKeyOf(row)"
              @click="downloadBundle(row)"
            >
              {{ row.downloaded ? '重新下载' : '下载' }}
            </el-button>
          </template>
        </el-table-column>
      </el-table>
      <div v-if="bundleProgress" class="download-status">
        <el-progress
          :percentage="bundlePercent"
          :status="bundleStatus"
          :stroke-width="6"
        />
        <p class="hint">{{ bundleProgress }}</p>
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, ref, onMounted, onBeforeUnmount } from 'vue';
import { ElMessage } from 'element-plus';
import {
  listDockerBundleArchitectures,
  openLocalDirectory,
  predownloadDockerBundle
} from '../../../api/tauri.js';
import { errorText } from '../../../shared/errors.js';
import { formatSize } from '../../../shared/format.js';

const emit = defineEmits(['go-settings']);

const bundles = ref([]);
const bundleWarnings = ref([]);
const bundleError = ref('');
const loadingBundles = ref(false);
const bundleDir = ref('');
const bundleProgress = ref('');
const bundlePercent = ref(0);
const bundleStatus = ref('');
const downloadingKey = ref('');

const latestOnly = ref(true);

let disposed = false;

const bundleKeyOf = (row) => `${row.arch}@${row.version}`;
const bundleRowKey = (row) => bundleKeyOf(row);
const downloadPercent = (event) => {
  const total = Number(event?.total) || 0;
  const downloaded = Number(event?.downloaded) || 0;
  if (total <= 0) return 0;
  return Math.min(100, Math.max(0, Math.round((downloaded / total) * 100)));
};
const versionCompare = (left, right) =>
  String(right.version || '').localeCompare(String(left.version || ''), undefined, {
    numeric: true,
    sensitivity: 'base'
  });
const sortedBundles = computed(() =>
  [...bundles.value].sort(
    (left, right) =>
      String(left.label || '').localeCompare(String(right.label || '')) ||
      versionCompare(left, right)
  )
);
const hasDownloadedBundles = computed(() => bundles.value.some((row) => row.downloaded));
const latestByGroup = (rows, keyOf) => {
  const seen = new Set();
  return rows.filter((row) => {
    const key = keyOf(row);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
};
const bundlesToShow = computed(() =>
  latestOnly.value
    ? latestByGroup(sortedBundles.value, (row) => row.label)
    : sortedBundles.value
);
const bundleHint = computed(() =>
  loadingBundles.value
    ? '正在读取版本'
    : latestOnly.value
      ? `每个架构显示最新版本 · 共 ${bundles.value.length} 个版本`
      : `${bundles.value.length} 个版本 · 包含 Docker Engine 与 Compose`
);

async function openDownloadDir(dir) {
  if (!dir) return;
  try {
    await openLocalDirectory(dir);
  } catch (error) {
    ElMessage.error(errorText(error, '无法打开下载目录，请确认目录已创建。'));
  }
}

async function loadBundles() {
  loadingBundles.value = true;
  bundleError.value = '';
  try {
    const response = await listDockerBundleArchitectures(true);
    if (disposed) return;
    bundles.value = response?.architectures || [];
    bundleDir.value = response?.downloadDir || '';
    bundleWarnings.value = response?.warnings || [];
  } catch (error) {
    if (disposed) return;
    bundles.value = [];
    bundleWarnings.value = [];
    bundleError.value = errorText(error);
  } finally {
    loadingBundles.value = false;
  }
}

async function downloadBundle(row) {
  const key = bundleKeyOf(row);
  if (downloadingKey.value) return;
  downloadingKey.value = key;
  bundleProgress.value = `正在下载 ${row.label} Docker ${row.version}`;
  bundlePercent.value = 0;
  bundleStatus.value = '';
  try {
    const response = await predownloadDockerBundle(
      { arch: row.arch, engineVersion: row.version },
      (event) => {
        const detail = event?.message || '';
        bundleProgress.value = detail
          ? `${row.label} Docker ${row.version} · ${detail}`
          : bundleProgress.value;
        bundlePercent.value = downloadPercent(event);
      }
    );
    row.downloaded = true;
    row.sizeBytes = response?.sizeBytes || row.sizeBytes;
    if (response?.path) row.path = response.path;
    bundlePercent.value = 100;
    bundleStatus.value = 'success';
    bundleProgress.value = `${row.label} Docker ${row.version} 已下载`;
    ElMessage.success('离线包已下载');
  } catch (error) {
    bundlePercent.value = 0;
    bundleStatus.value = 'exception';
    bundleProgress.value = errorText(error);
    ElMessage.error(errorText(error));
  } finally {
    downloadingKey.value = '';
  }
}

onMounted(loadBundles);
onBeforeUnmount(() => {
  disposed = true;
});
</script>

<style scoped>
.page-view {
  display: flex;
  flex-direction: column;
  gap: 16px;
}
.page-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
}
.page-header > div:first-child {
  flex: 1;
  min-width: 0;
}
.header-actions {
  flex: none;
  flex-wrap: nowrap;
}
.header-actions :deep(.el-checkbox) {
  margin-right: 4px;
}
.page-title {
  font-size: 18px;
  font-weight: 650;
  color: var(--text-main);
}
.page-subtitle {
  margin-top: 6px;
  color: var(--text-muted);
  font-size: 12.5px;
  line-height: 1.6;
}
.section-card {
  padding: 18px 20px;
}
.card-title-bar {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 12px;
}
.card-title-bar h3 {
  font-size: 14px;
  font-weight: 650;
  color: var(--text-main);
}
.dir-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  padding: 10px 12px;
  margin-bottom: 14px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  background: var(--panel-subtle);
}
.dir-label {
  font-size: 12px;
  color: var(--text-secondary);
}
.path-text {
  font-size: 11px;
  padding: 3px 8px;
  border-radius: 6px;
  color: var(--primary-color);
  background: rgba(66, 133, 244, 0.08);
  font-family: "SFMono-Regular", Menlo, Consolas, monospace;
  overflow-wrap: anywhere;
}
.section-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 12px;
  flex-wrap: wrap;
}
.section-actions .hint {
  margin: 0;
}
.download-status {
  margin-top: 12px;
  padding: 12px 14px;
  background: var(--panel-subtle);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
}
.download-status .hint {
  margin: 8px 0 0;
}
.hint {
  margin: 8px 0 0;
  color: var(--text-muted);
  font-size: 12px;
  line-height: 1.6;
}
</style>
