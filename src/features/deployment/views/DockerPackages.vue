<template>
  <div class="page-view">
    <div class="page-header">
      <div>
        <h2 class="page-title">系统环境与离线包</h2>
        <p class="page-subtitle">
          查看本机已下载的 Docker 离线安装包；需要新版本时可手动获取在线版本并下载。
        </p>
      </div>
      <div class="header-actions">
        <el-checkbox v-if="remoteLoaded" v-model="latestOnly">仅显示最新版本</el-checkbox>
        <el-button
          type="primary"
          plain
          :loading="loadingRemote"
          @click="loadRemoteBundles"
        >
          {{ remoteLoaded ? '刷新在线版本' : '获取在线版本' }}
        </el-button>
      </div>
    </div>

    <el-alert
      v-if="bundleError"
      :title="bundleError"
      type="error"
      :closable="false"
      show-icon
    >
      <el-button size="small" @click="retryLoad">重试</el-button>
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
        v-loading="loadingLocal || loadingRemote"
        :data="bundlesToShow"
        size="small"
        class="bundle-table"
        :row-key="bundleRowKey"
        :empty-text="remoteLoaded ? '暂无可用版本' : '暂无已下载的离线包，可点击「获取在线版本」下载'"
      >
        <el-table-column prop="label" label="架构" min-width="180" />
        <el-table-column prop="version" label="Docker 版本" min-width="130" />
        <el-table-column label="Compose" min-width="120">
          <template #default="{ row }">{{ row.composeVersion || '—' }}</template>
        </el-table-column>
        <el-table-column label="大小" min-width="110">
          <template #default="{ row }">
            {{ row.downloaded ? formatSize(row.sizeBytes) : '—' }}
          </template>
        </el-table-column>
        <el-table-column label="状态" min-width="100">
          <template #default="{ row }">
            <el-tag size="small" :type="row.downloaded ? 'success' : 'info'" effect="plain">
              {{ row.downloaded ? '已下载' : '可下载' }}
            </el-tag>
          </template>
        </el-table-column>
        <el-table-column label="操作" width="130" align="right">
          <template #default="{ row }">
            <el-button
              size="small"
              :loading="downloadingKey === bundleKeyOf(row)"
              :disabled="Boolean(downloadingKey) && downloadingKey !== bundleKeyOf(row)"
              @click="downloadBundle(row)"
            >
              {{ row.downloaded ? '重新下载' : '下载' }}
            </el-button>
          </template>
        </el-table-column>
      </el-table>
    </div>

    <TaskProgressDialog
      v-model:visible="downloadDialogVisible"
      :title="downloadingKey ? '正在下载离线包' : '下载结果'"
      :running="Boolean(downloadingKey)"
      :percent="bundlePercent"
      :status="bundleStatus"
      :stage-text="bundleProgress"
      :summary="!downloadingKey && bundleProgress ? bundleProgress : ''"
      :summary-type="bundleStatus === 'exception' ? 'error' : bundleStatus === 'success' ? 'success' : 'info'"
    />
  </div>
</template>

<script setup>
import { computed, ref, onMounted, onBeforeUnmount } from 'vue';
import { ElMessage } from 'element-plus';
import TaskProgressDialog from '../../../shared/components/TaskProgressDialog.vue';
import {
  getImageLibrarySettings,
  listDockerBundleArchitectures,
  listLocalDockerBundles,
  openLocalDirectory,
  predownloadDockerBundle
} from '../../../api/tauri.js';
import { errorText } from '../../../shared/errors.js';
import { formatSize } from '../../../shared/format.js';

const emit = defineEmits(['go-settings']);

const bundles = ref([]);
const bundleWarnings = ref([]);
const bundleError = ref('');
const loadingLocal = ref(false);
const loadingRemote = ref(false);
const remoteLoaded = ref(false);
const lastLoadSource = ref('local');
const bundleDir = ref('');
const bundleProgress = ref('');
const bundlePercent = ref(0);
const bundleStatus = ref('');
const downloadingKey = ref('');
const downloadDialogVisible = ref(false);

const latestOnly = ref(true);

let disposed = false;
let loadRequestId = 0;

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
  remoteLoaded.value && latestOnly.value
    ? latestByGroup(sortedBundles.value, (row) => row.label)
    : sortedBundles.value
);
const bundleHint = computed(() => {
  if (loadingRemote.value) return '正在获取在线版本';
  if (loadingLocal.value) return '正在读取本机已下载安装包';
  if (!remoteLoaded.value) {
    return `已下载 ${bundles.value.length} 个离线包 · 点击右上角「获取在线版本」可下载新版本`;
  }
  return latestOnly.value
    ? `每个架构显示最新版本 · 共 ${bundles.value.length} 个版本`
    : `${bundles.value.length} 个版本 · 包含 Docker Engine 与 Compose`;
});

async function openDownloadDir(dir) {
  if (!dir) return;
  try {
    await openLocalDirectory(dir);
  } catch (error) {
    ElMessage.error(errorText(error, '无法打开下载目录，请确认目录已创建。'));
  }
}

async function loadLocalBundles() {
  const requestId = ++loadRequestId;
  lastLoadSource.value = 'local';
  loadingRemote.value = false;
  loadingLocal.value = true;
  bundleError.value = '';
  try {
    const [localItems, settings] = await Promise.all([
      listLocalDockerBundles(),
      getImageLibrarySettings().catch(() => null)
    ]);
    if (disposed || requestId !== loadRequestId) return;
    bundleDir.value = settings?.dockerBundleDir || bundleDir.value;
    bundles.value = (localItems || []).map((item) => ({
      arch: item.arch,
      label: item.label,
      version: item.version,
      composeVersion: item.composeVersion || '',
      sizeBytes: item.sizeBytes,
      downloaded: true,
      path: item.path
    }));
  } catch (error) {
    if (disposed || requestId !== loadRequestId) return;
    bundleError.value = errorText(error, '读取本机 Docker 环境离线包失败');
  } finally {
    if (requestId === loadRequestId) loadingLocal.value = false;
  }
}

async function loadRemoteBundles() {
  const requestId = ++loadRequestId;
  lastLoadSource.value = 'remote';
  loadingLocal.value = false;
  loadingRemote.value = true;
  bundleError.value = '';
  try {
    const response = await listDockerBundleArchitectures(true);
    if (disposed || requestId !== loadRequestId) return;
    bundles.value = response?.architectures || [];
    bundleDir.value = response?.downloadDir || bundleDir.value;
    bundleWarnings.value = response?.warnings || [];
    remoteLoaded.value = true;
  } catch (error) {
    if (disposed || requestId !== loadRequestId) return;
    bundleWarnings.value = [];
    bundleError.value = errorText(error);
  } finally {
    if (requestId === loadRequestId) loadingRemote.value = false;
  }
}

function retryLoad() {
  if (lastLoadSource.value === 'remote') {
    loadRemoteBundles();
  } else {
    loadLocalBundles();
  }
}

async function downloadBundle(row) {
  const key = bundleKeyOf(row);
  if (downloadingKey.value) return;
  downloadingKey.value = key;
  downloadDialogVisible.value = true;
  bundleProgress.value = `正在下载 ${row.label} Docker ${row.version}`;
  bundlePercent.value = 0;
  bundleStatus.value = '';
  try {
    const response = await predownloadDockerBundle(
      { arch: row.arch, engineVersion: row.version },
      (event) => {
        if (disposed) return;
        const detail = event?.message || '';
        bundleProgress.value = detail
          ? `${row.label} Docker ${row.version} · ${detail}`
          : bundleProgress.value;
        bundlePercent.value = downloadPercent(event);
      }
    );
    if (disposed) return;
    row.downloaded = true;
    row.sizeBytes = response?.sizeBytes || row.sizeBytes;
    if (response?.path) row.path = response.path;
    bundlePercent.value = 100;
    bundleStatus.value = 'success';
    bundleProgress.value = `${row.label} Docker ${row.version} 已下载`;
    ElMessage.success('离线包已下载');
  } catch (error) {
    if (disposed) return;
    bundlePercent.value = 0;
    bundleStatus.value = 'exception';
    bundleProgress.value = errorText(error);
    ElMessage.error(errorText(error));
  } finally {
    if (!disposed) downloadingKey.value = '';
  }
}

onMounted(loadLocalBundles);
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
.bundle-table {
  width: 100%;
  background: transparent;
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
