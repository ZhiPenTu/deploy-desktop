<template>
  <div class="page-view">
    <div class="page-header">
      <div>
        <h2 class="page-title">离线包下载</h2>
        <p class="page-subtitle">
          提前下载 Docker 安装包。Linux 一体包可直接用于主机「一键安装」，Windows 与 macOS 安装包仅供下载。
        </p>
      </div>
      <div class="header-actions">
        <el-button :loading="loadingBundles" @click="loadAll">重新获取</el-button>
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
        <span class="hint">包含 Docker Engine 与 Compose，可在主机状态或部署向导中一键安装</span>
      </div>
      <el-table v-loading="loadingBundles" :data="bundles" size="small" empty-text="暂无可用版本">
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
      <p v-if="bundleProgress" class="hint">{{ bundleProgress }}</p>
    </div>

    <div class="section-card card-surface">
      <div class="card-title-bar">
        <h3>Docker Desktop（Windows / macOS）</h3>
        <span class="hint">保存到默认下载目录，不需要选择保存位置</span>
      </div>
      <el-alert
        v-if="desktopError"
        :title="desktopError"
        type="warning"
        :closable="false"
        show-icon
      />
      <template v-else>
        <el-table
          v-loading="loadingDesktop"
          :data="desktopPackages"
          size="small"
          empty-text="暂无可用版本"
        >
          <el-table-column label="平台" width="150">
            <template #default="{ row }">{{ platformLabel(row.platform) }}</template>
          </el-table-column>
          <el-table-column prop="version" label="版本" width="130" />
          <el-table-column label="架构" width="110">
            <template #default="{ row }">{{ row.arch }}</template>
          </el-table-column>
          <el-table-column prop="fileName" label="文件名" min-width="220" />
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
                :loading="downloadingKey === desktopKeyOf(row)"
                @click="downloadDesktop(row)"
              >
                {{ row.downloaded ? '重新下载' : '下载' }}
              </el-button>
            </template>
          </el-table-column>
        </el-table>
        <p v-if="desktopProgress" class="hint">{{ desktopProgress }}</p>
      </template>
    </div>
  </div>
</template>

<script setup>
import { ref, onMounted, onBeforeUnmount } from 'vue';
import { ElMessage } from 'element-plus';
import {
  downloadDockerOfflinePackage,
  listDockerBundleArchitectures,
  listDockerOfflinePackages,
  predownloadDockerBundle
} from '../../../api/tauri.js';
import { errorText } from '../../../shared/errors.js';
import { formatSize } from '../../../shared/format.js';

const PLATFORM_LABELS = { windows: 'Windows', macos: 'macOS', linux: 'Linux' };

const bundles = ref([]);
const bundleWarnings = ref([]);
const bundleError = ref('');
const loadingBundles = ref(false);
const bundleProgress = ref('');
const downloadingKey = ref('');

const desktopPackages = ref([]);
const desktopError = ref('');
const desktopDir = ref('');
const loadingDesktop = ref(false);
const desktopProgress = ref('');

let disposed = false;

const bundleKeyOf = (row) => `${row.arch}@${row.version}`;
const desktopKeyOf = (row) => `${row.platform}@${row.arch}@${row.version}@${row.build || ''}`;
const platformLabel = (platform) => PLATFORM_LABELS[platform] || platform;

async function loadBundles() {
  loadingBundles.value = true;
  bundleError.value = '';
  try {
    const response = await listDockerBundleArchitectures(true);
    if (disposed) return;
    bundles.value = response?.architectures || [];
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

async function loadDesktop() {
  loadingDesktop.value = true;
  desktopError.value = '';
  try {
    const response = await listDockerOfflinePackages();
    if (disposed) return;
    desktopDir.value = response?.downloadDir || '';
    desktopPackages.value = (response?.packages || []).filter(
      (item) => item.platform === 'windows' || item.platform === 'macos'
    );
    const warnings = response?.warnings || [];
    if (warnings.length) desktopError.value = warnings.join('；');
  } catch (error) {
    if (disposed) return;
    desktopPackages.value = [];
    desktopError.value = errorText(error);
  } finally {
    loadingDesktop.value = false;
  }
}

function loadAll() {
  void loadBundles();
  void loadDesktop();
}

async function downloadBundle(row) {
  const key = bundleKeyOf(row);
  if (downloadingKey.value) return;
  downloadingKey.value = key;
  bundleProgress.value = `正在下载 ${row.label} Docker ${row.version}`;
  try {
    const response = await predownloadDockerBundle(
      { arch: row.arch, engineVersion: row.version },
      (event) => {
        bundleProgress.value = event?.message || bundleProgress.value;
      }
    );
    row.downloaded = true;
    row.sizeBytes = response?.sizeBytes || row.sizeBytes;
    bundleProgress.value = `${row.label} Docker ${row.version} 已下载`;
    ElMessage.success('离线包已下载');
  } catch (error) {
    bundleProgress.value = '';
    ElMessage.error(errorText(error));
  } finally {
    downloadingKey.value = '';
  }
}

async function downloadDesktop(row) {
  const key = desktopKeyOf(row);
  if (downloadingKey.value) return;
  if (!desktopDir.value) {
    ElMessage.error('未获取到默认下载目录，请重新获取');
    return;
  }
  downloadingKey.value = key;
  desktopProgress.value = `正在下载 ${row.fileName}`;
  try {
    await downloadDesktopPackage(row);
    desktopProgress.value = `${row.fileName} 已下载`;
    ElMessage.success('安装包已下载');
  } catch (error) {
    desktopProgress.value = '';
    ElMessage.error(errorText(error));
  } finally {
    downloadingKey.value = '';
  }
}

async function downloadDesktopPackage(row) {
  const savePath = `${desktopDir.value.replace(/\/+$/, '')}/${row.fileName}`;
  await downloadDockerOfflinePackage(row, savePath, (event) => {
    const total = Number(event?.total) || 0;
    const downloaded = Number(event?.downloaded) || 0;
    if (total > 0) {
      desktopProgress.value = `正在下载 ${row.fileName} ${Math.round((downloaded / total) * 100)}%`;
    }
  });
}

onMounted(loadAll);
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
.hint {
  margin: 8px 0 0;
  color: var(--text-muted);
  font-size: 12px;
  line-height: 1.6;
}
</style>
