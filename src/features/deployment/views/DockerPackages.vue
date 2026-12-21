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
        <el-table-column label="操作" width="180" align="right">
          <template #default="{ row }">
            <div class="row-actions">
              <el-button
                v-if="row.downloaded"
                size="small"
                type="primary"
                plain
                :loading="installingKey === bundleKeyOf(row)"
                :disabled="
                  Boolean(downloadingKey) ||
                  (Boolean(installingKey) && installingKey !== bundleKeyOf(row))
                "
                @click="openInstallDialog(row)"
              >
                安装
              </el-button>
              <el-button
                size="small"
                :loading="downloadingKey === bundleKeyOf(row)"
                :disabled="
                  (Boolean(downloadingKey) && downloadingKey !== bundleKeyOf(row)) ||
                  Boolean(installingKey)
                "
                @click="downloadBundle(row)"
              >
                {{ row.downloaded ? '重新下载' : '下载' }}
              </el-button>
            </div>
          </template>
        </el-table-column>
      </el-table>
    </div>

    <el-dialog
      v-model="installDialogVisible"
      title="安装 Docker 与 Compose"
      width="520px"
      append-to-body
      :close-on-click-modal="!Boolean(installingKey)"
      :close-on-press-escape="!Boolean(installingKey)"
    >
      <div v-if="installTargetRow" class="install-dialog-body">
        <div class="install-bundle-summary">
          <div class="summary-row">
            <span class="summary-label">安装包</span>
            <span class="summary-value">
              {{ installTargetRow.label }} · Docker {{ installTargetRow.version }}
              <template v-if="installTargetRow.composeVersion">
                / Compose {{ installTargetRow.composeVersion }}
              </template>
            </span>
          </div>
          <div class="summary-row">
            <span class="summary-label">文件大小</span>
            <span class="summary-value">{{ formatSize(installTargetRow.sizeBytes) }}</span>
          </div>
        </div>

        <el-form label-position="top" class="install-form">
          <el-form-item label="安装目标">
            <el-radio-group v-model="installMode">
              <el-radio-button value="local">当前机器</el-radio-button>
              <el-radio-button value="remote">远程机器</el-radio-button>
            </el-radio-group>
          </el-form-item>

          <template v-if="installMode === 'local'">
            <el-alert
              title="将使用该离线包在当前机器安装 Docker 与 Compose"
              description="仅适用于 Linux 系统，且架构需与当前机器一致。安装过程会修改系统服务配置；如当前账户非管理员，将提示输入登录密码。"
              type="info"
              :closable="false"
              show-icon
            />
          </template>

          <template v-else>
            <el-form-item label="目标远程主机">
              <el-select
                v-model="selectedRemoteHostId"
                class="remote-host-select"
                placeholder="请选择远程主机"
                :loading="connectionInventory.loading"
                :disabled="!remoteHosts.length"
              >
                <el-option
                  v-for="host in remoteHosts"
                  :key="host.id"
                  :value="host.id"
                  :label="`${host.name} · ${host.address}:${host.port || 22}`"
                />
              </el-select>
            </el-form-item>

            <el-alert
              v-if="!remoteHosts.length"
              title="还没有保存的远程主机"
              description="请先在「主机管理」中添加 SSH 远程主机并配置登录凭证。"
              type="warning"
              :closable="false"
              show-icon
            />
            <div v-else-if="selectedRemoteSummary" class="remote-target-note">
              将通过 SSH（{{ selectedRemoteSummary.user }}@{{ selectedRemoteSummary.host }}:{{ selectedRemoteSummary.port }}）上传离线包并安装 Docker 与 Compose，可能修改目标主机系统服务配置。
            </div>
          </template>
        </el-form>
      </div>
      <template #footer>
        <el-button @click="installDialogVisible = false">取消</el-button>
        <el-button type="primary" :disabled="!canStartInstall" @click="startInstall">
          开始安装
        </el-button>
      </template>
    </el-dialog>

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

    <TaskProgressDialog
      v-model:visible="installProgressDialogVisible"
      :title="installingKey ? '正在安装 Docker 与 Compose' : '安装结果'"
      width="620px"
      :running="Boolean(installingKey)"
      :percent="installPercent"
      :status="installStatus"
      :stage-text="installMessage"
      :summary="!installingKey && installSummary ? installSummary : ''"
      :summary-type="installStatus === 'exception' ? 'error' : installStatus === 'success' ? 'success' : 'info'"
    >
      <ul v-if="installSteps.length" class="install-step-list">
        <li v-for="(item, index) in installSteps" :key="index">
          <el-tag size="small" :type="item.status === 'failed' ? 'danger' : 'success'">
            {{ item.status === 'failed' ? '失败' : '完成' }}
          </el-tag>
          <span>{{ item.message }}</span>
        </li>
      </ul>
    </TaskProgressDialog>
  </div>
</template>

<script setup>
import { computed, ref, onMounted, onBeforeUnmount } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import TaskProgressDialog from '../../../shared/components/TaskProgressDialog.vue';
import {
  getImageLibrarySettings,
  installDockerEngineAuto,
  listDockerBundleArchitectures,
  listLocalDockerBundles,
  openLocalDirectory,
  predownloadDockerBundle
} from '../../../api/tauri.js';
import {
  connection,
  connectionInventory,
  connectionValuesForHost,
  isLocalHost,
  refreshConnectionInventory
} from '../../connections/state.js';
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

const installDialogVisible = ref(false);
const installTargetRow = ref(null);
const installMode = ref('local');
const selectedRemoteHostId = ref('');
const installingKey = ref('');
const installProgressDialogVisible = ref(false);
const installMessage = ref('');
const installSummary = ref('');
const installPercent = ref(0);
const installStatus = ref('');
const installSteps = ref([]);

const latestOnly = ref(true);

const remoteHosts = computed(() =>
  (connectionInventory.hosts || []).filter((host) => !isLocalHost(host))
);

const selectedRemoteSummary = computed(() => {
  if (!selectedRemoteHostId.value) return null;
  const values = connectionValuesForHost(selectedRemoteHostId.value);
  if (!values.remoteHost) return null;
  return {
    host: values.remoteHost,
    port: values.remotePort || 22,
    user: values.remoteUser || 'root',
    keyPath: values.remoteKey || null
  };
});

const canStartInstall = computed(() => {
  if (!installTargetRow.value || Boolean(installingKey.value)) return false;
  if (installMode.value === 'local') return true;
  return Boolean(selectedRemoteSummary.value);
});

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

async function openInstallDialog(row) {
  if (downloadingKey.value || installingKey.value) return;
  installTargetRow.value = row;
  installDialogVisible.value = true;
  if (!connectionInventory.hosts.length && !connectionInventory.loading) {
    try {
      await refreshConnectionInventory();
    } catch {
      // 保留当前主机列表状态，由表单空态提示
    }
  }
  if (!selectedRemoteHostId.value || !remoteHosts.value.some((h) => h.id === selectedRemoteHostId.value)) {
    const preferred =
      remoteHosts.value.find((h) => h.id === connection.activeHostId) || remoteHosts.value[0];
    selectedRemoteHostId.value = preferred?.id || '';
  }
}

async function startInstall() {
  const row = installTargetRow.value;
  if (!row || installingKey.value) return;
  const isRemote = installMode.value === 'remote';
  const remote = isRemote ? selectedRemoteSummary.value : null;
  if (isRemote && !remote) return;

  const targetDesc = isRemote
    ? `${remote.user}@${remote.host}:${remote.port}`
    : '当前机器';

  installDialogVisible.value = false;
  installingKey.value = bundleKeyOf(row);
  installProgressDialogVisible.value = true;
  installSteps.value = [];
  installPercent.value = 0;
  installStatus.value = '';
  installSummary.value = '';
  installMessage.value = isRemote
    ? `正在连接目标主机 ${remote.host} 并准备安装`
    : '正在准备本机安装 Docker 与 Compose';

  const runInstall = async (sudoPassword = null) =>
    await installDockerEngineAuto(
      isRemote
        ? {
            host: remote.host,
            port: remote.port,
            user: remote.user,
            keyPath: remote.keyPath,
            arch: row.arch,
            engineVersion: row.version,
            sudoPassword
          }
        : {
            arch: row.arch,
            engineVersion: row.version,
            sudoPassword
          },
      (event) => {
        if (disposed) return;
        installMessage.value = event?.message || installMessage.value;
        const total = Number(event?.total) || 0;
        const downloaded = Number(event?.downloaded) || 0;
        if (total > 0) {
          installPercent.value = Math.min(99, Math.round((downloaded / total) * 100));
        }
      }
    );

  try {
    let response = await runInstall(null);
    if (disposed) return;
    const firstFailed = (response?.steps || []).find((step) => step.status === 'failed');
    const firstErr = firstFailed?.message || response?.errorMessage || '';
    if (!response?.success && /sudo|root 权限/i.test(firstErr)) {
      try {
        const promptTitle = isRemote
          ? `目标主机当前用户（${remote.user}）需要管理员密码才能安装 Docker。请输入该用户的登录密码继续安装：`
          : '当前账户需要管理员密码才能在本机安装 Docker。请输入当前账户的登录密码继续安装：';
        const { value } = await ElMessageBox.prompt(promptTitle, '输入管理员密码', {
          inputType: 'password',
          inputPlaceholder: '请输入登录密码',
          confirmButtonText: '继续安装',
          cancelButtonText: '取消'
        });
        if (value) {
          installSteps.value = [];
          installMessage.value = `正在使用管理员权限在 ${targetDesc} 安装 Docker 与 Compose`;
          response = await runInstall(value);
          if (disposed) return;
        }
      } catch {
        // 用户取消输入密码，保留原有失败提示
      }
    }

    installSteps.value = response?.steps || [];
    if (!response?.success) {
      const failed = installSteps.value.find((step) => step.status === 'failed');
      const reason = failed?.message || response?.errorMessage || 'Docker 安装未完成';
      installStatus.value = 'exception';
      installSummary.value = `安装失败：${reason}`;
      installMessage.value = reason;
      ElMessage.error(installSummary.value);
      return;
    }

    installPercent.value = 100;
    installStatus.value = 'success';
    installMessage.value = '安装完成';
    installSummary.value = `已在 ${targetDesc} 完成 Docker ${row.version} 与 Compose 安装`;
    ElMessage.success('Docker 与 Compose 安装完成');
  } catch (error) {
    if (disposed) return;
    const reason = errorText(error, '安装 Docker 失败');
    installStatus.value = 'exception';
    installSummary.value = reason;
    installMessage.value = reason;
    ElMessage.error(reason);
  } finally {
    if (!disposed) installingKey.value = '';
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
.row-actions {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
}
.install-dialog-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
}
.install-bundle-summary {
  padding: 10px 12px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  background: var(--panel-subtle);
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.summary-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  font-size: 12.5px;
}
.summary-label {
  color: var(--text-secondary);
}
.summary-value {
  color: var(--text-main);
  font-weight: 500;
}
.install-form :deep(.el-form-item:last-child) {
  margin-bottom: 0;
}
.remote-host-select {
  width: 100%;
}
.remote-target-note {
  font-size: 12px;
  color: var(--text-secondary);
  line-height: 1.6;
}
.install-step-list {
  margin: 0;
  padding: 0;
  list-style: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.install-step-list li {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12.5px;
  color: var(--text-main);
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
