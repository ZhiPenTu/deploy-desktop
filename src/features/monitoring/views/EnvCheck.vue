<template>
  <div class="page-view">
    <div class="page-header">
      <div>
        <h2 class="page-title">主机状态</h2>
        <p class="page-subtitle">{{ targetSummary }}</p>
      </div>
      <div class="header-actions">
        <el-button @click="$emit('go-hosts')">返回主机列表</el-button>
        <el-button type="primary" :loading="loading" @click="fetchEnv">
          <el-icon><Refresh /></el-icon>
          <span>重新检查</span>
        </el-button>
      </div>
    </div>

    <el-alert v-if="readError" :title="readError" type="error" :closable="false" show-icon class="read-error" />

    <el-alert
      v-if="!host"
      title="暂不可用"
      description="请先在主机列表中选择要检查的主机。"
      type="info"
      show-icon
      :closable="false"
    />

    <div class="section-card card-surface host-summary" v-if="host">
      <div class="summary-title">{{ host.name }}</div>
      <div class="summary-tags">
        <el-tag size="small" :type="isRemote ? 'primary' : 'info'" effect="plain">
          {{ isRemote ? 'SSH 主机' : '本机' }}
        </el-tag>
      </div>
      <div class="summary-grid">
        <div class="info-row">
          <span class="k">{{ isRemote ? 'SSH 地址' : '目标位置' }}</span>
          <span class="v">{{ targetText }}</span>
        </div>
      </div>
    </div>

    <div class="metrics-grid" v-if="host && env">
      <div class="metric-box card-surface">
        <span class="icon-tile">
          <el-icon><Monitor /></el-icon>
        </span>
        <div class="info">
          <div class="label">操作系统与架构</div>
          <div class="value">{{ env.os_release }}</div>
          <div class="sub">{{ env.os }} / {{ env.arch }}</div>
        </div>
      </div>

      <div class="metric-box card-surface">
        <span class="icon-tile neutral">
          <el-icon><Cpu /></el-icon>
        </span>
        <div class="info">
          <div class="label">CPU 核心数</div>
          <div class="value">{{ env.cpu_cores }} 核心</div>
          <div class="sub">多线程并行计算</div>
        </div>
      </div>

      <div class="metric-box card-surface">
        <span class="icon-tile warning">
          <el-icon><Odometer /></el-icon>
        </span>
        <div class="info">
          <div class="label">物理内存容量</div>
          <div class="value">{{ env.total_memory_mb }} MB</div>
          <div class="sub">可用 {{ env.available_memory_mb }} MB，建议不低于 16 GB</div>
        </div>
      </div>

      <div class="metric-box card-surface">
        <span class="icon-tile success">
          <el-icon><FolderOpened /></el-icon>
        </span>
        <div class="info">
          <div class="label">分区剩余容量</div>
          <div class="value">{{ env.disk_available_gb }} GB</div>
          <div class="sub">建议预留不少于 30 GB</div>
        </div>
      </div>
    </div>

    <div class="section-card card-surface" v-if="env">
      <div class="card-title-bar">
        <h3>Docker 容器引擎</h3>
        <el-tag v-if="env.docker_running" type="success">正常运行中</el-tag>
        <el-tag v-else-if="env.docker_installed" type="warning">已安装未启动</el-tag>
        <el-tag v-else type="danger">未安装</el-tag>
      </div>

      <div class="docker-details">
        <div class="detail-row">
          <span class="k">Docker 版本</span>
          <span class="v">{{ env.docker_version || '未检测到' }}</span>
        </div>
        <div class="detail-row">
          <span class="k">Docker Compose</span>
          <span class="v">{{ env.compose_version || '未检测到插件' }}</span>
        </div>
      </div>

      <div
        v-if="!isRemote && env.docker_installed && !env.docker_running && env.docker_permission_denied"
        class="install-prompt"
      >
        <el-alert
          title="当前账户无权访问本机 Docker"
          description="已检测到本机 Docker，点击「一键修复 Docker 权限」并输入当前系统账户密码即可自动授权。"
          type="warning"
          show-icon
          :closable="false"
        />
        <div class="install-action">
          <el-button
            type="primary"
            :loading="fixingDockerPermission"
            @click="handleFixDockerPermission"
          >
            一键修复 Docker 权限
          </el-button>
        </div>
      </div>

      <div
        v-else-if="!env.docker_running || !env.compose_installed"
        class="install-prompt"
      >
        <el-alert
          title="Docker 或 Compose 未就绪"
          description="选择离线包版本后点「一键安装」；已下载的版本断网也能安装，未下载的版本会先联网下载。"
          type="warning"
          show-icon
          :closable="false"
        />
        <div class="install-action">
          <el-select
            class="bundle-select"
            :model-value="bundleSelection"
            :disabled="autoInstalling || bundleLoading"
            :no-data-text="bundleError || '暂无可用离线包'"
            @update:model-value="bundleOptions.selectArch($event)"
          >
            <el-option
              v-for="item in bundleChoices"
              :key="`${item.arch}@${item.version}`"
              :value="`${item.arch}@${item.version}`"
              :label="`${item.label} ${item.version} · ${item.downloaded ? '已下载' : '可下载'}`"
            />
          </el-select>
          <el-button
            type="primary"
            :loading="autoInstalling"
            :disabled="bundleLoading"
            @click="handleAutoInstall"
          >
            一键安装 Docker 与 Compose
          </el-button>
          <el-button link type="primary" @click="$emit('go-packages')">
            打开系统环境与离线包
          </el-button>
        </div>
        <div v-if="autoInstalling || autoInstallMessage" class="install-progress">
          <el-progress :percentage="autoInstallPercent" />
          <p class="hint">{{ autoInstallMessage }}</p>
        </div>
        <ul v-if="autoInstallSteps.length" class="install-steps">
          <li v-for="(item, index) in autoInstallSteps" :key="index">
            <el-tag size="small" :type="item.status === 'failed' ? 'danger' : 'success'">
              {{ item.status === 'failed' ? '失败' : '完成' }}
            </el-tag>
            <span>{{ item.message }}</span>
          </li>
        </ul>
      </div>
    </div>

    <div class="section-card card-surface" v-if="env && env.issues.length > 0">
      <div class="card-title-bar">
        <h3>诊断建议</h3>
      </div>
      <div class="issues-list">
        <div v-for="(iss, idx) in env.issues" :key="idx" class="issue-item">
          <el-icon class="issue-icon"><WarningFilled /></el-icon>
          <span>{{ iss }}</span>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onScopeDispose, watch } from 'vue';
import {
  Cpu,
  FolderOpened,
  Monitor,
  Odometer,
  Refresh,
  WarningFilled
} from '@element-plus/icons-vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import {
  checkLocalEnv,
  checkRemoteEnv,
  fixLocalDockerPermission,
  installDockerEngineAuto
} from '../../../api/tauri.js';
import { credentialById } from '../../connections/state.js';
import { projectState } from '../../../config/project.js';
import { createRequestScope } from '../../../shared/async/requestScope.js';
import { useDockerBundleOptions } from '../../deployment/composables/useDockerBundleOptions.js';

const props = defineProps({
  host: {
    type: Object,
    default: null
  },
  connection: {
    type: Object,
    required: true
  }
});

defineEmits(['go-hosts', 'go-packages']);

const isRemote = computed(() => props.host?.kind !== 'local');
const loading = ref(false);
const fixingDockerPermission = ref(false);
const autoInstalling = ref(false);
const autoInstallMessage = ref('');
const autoInstallPercent = ref(0);
const autoInstallSteps = ref([]);
const env = ref(null);
const readError = ref('');
const bundleOptions = useDockerBundleOptions();
const bundleChoices = bundleOptions.options;
const bundleArch = bundleOptions.arch;
const bundleSelection = bundleOptions.selection;
const bundleLoading = bundleOptions.loading;
const bundleError = bundleOptions.error;
const envRequests = createRequestScope();
onScopeDispose(() => envRequests.dispose());
const credential = computed(() => credentialById(props.host?.credentialId));
const isProjectHost = computed(() => Boolean(props.host?.id) && props.host.id === projectState.project?.hostId);
const checkDir = computed(() => (
  isProjectHost.value ? props.connection.deployDir || props.connection.installDir : ''
));
const targetText = computed(() => (
  isRemote.value
    ? `${props.host?.address || '未配置地址'}:${props.host?.port || 22}`
    : '当前电脑'
));
const targetSummary = computed(() => (
  props.host
    ? `检查「${props.host.name}」的硬件指标与 Docker 守护进程状态`
    : '选择主机后检查其硬件指标与 Docker 守护进程状态'
));

const fetchEnv = async () => {
  const ticket = envRequests.begin();
  readError.value = '';
  loading.value = false;
  if (!props.host) return;
  loading.value = true;
  try {
    const response = isRemote.value
      ? await checkRemoteEnv(
          props.host.address,
          props.host.port || 22,
          credential.value?.username || props.connection.remoteUser || 'root',
          credential.value?.privateKeyPath || props.connection.remoteKey || null
        )
      : await checkLocalEnv(checkDir.value || undefined);
    if (envRequests.isCurrent(ticket)) {
      env.value = response;
      await bundleOptions.load(response?.arch || '');
    }
  } catch (e) {
    if (!envRequests.isCurrent(ticket)) return;
    env.value = null;
    readError.value = isRemote.value
      ? '无法连接目标主机，请确认已连接对应局域网或 VPN，再检查 SSH 地址和凭证。'
      : '无法读取本机状态，请检查 Docker 和部署目录后重试。';
  } finally {
    if (envRequests.isCurrent(ticket)) loading.value = false;
  }
};

const handleFixDockerPermission = async () => {
  if (fixingDockerPermission.value || isRemote.value) return;
  fixingDockerPermission.value = true;
  try {
    let response;
    try {
      response = await fixLocalDockerPermission(null);
    } catch (firstError) {
      const msg = String(firstError?.message || firstError || '');
      if (!/登录密码|管理员权限/i.test(msg)) {
        throw firstError;
      }
      let password = '';
      try {
        const promptRes = await ElMessageBox.prompt(
          '需要管理员权限才能为当前账户开通本机 Docker 访问权限。请输入当前系统账户的登录密码：',
          '授权本机 Docker 权限',
          {
            inputType: 'password',
            inputPlaceholder: '请输入当前账户登录密码',
            confirmButtonText: '确认授权',
            cancelButtonText: '取消'
          }
        );
        password = promptRes?.value || '';
      } catch {
        return;
      }
      if (!password) return;
      response = await fixLocalDockerPermission(password);
    }
    if (response?.message) {
      ElMessage.success(response.message);
    }
    await fetchEnv();
  } catch (e) {
    ElMessage.error(String(e?.message || e || '修复本机 Docker 权限失败，请重试。'));
  } finally {
    fixingDockerPermission.value = false;
  }
};

const handleAutoInstall = async () => {
  autoInstalling.value = true;
  autoInstallSteps.value = [];
  autoInstallMessage.value = '正在检测目标主机架构';
  autoInstallPercent.value = 0;
  try {
    const remoteUser = credential.value?.username || props.connection.remoteUser || 'root';
    const runInstall = async (sudoPassword = null) =>
      await installDockerEngineAuto(
        isRemote.value
          ? {
              host: props.host.address,
              port: props.host.port || 22,
              user: remoteUser,
              keyPath: credential.value?.privateKeyPath || props.connection.remoteKey || null,
              arch: bundleArch.value || null,
              engineVersion: bundleOptions.version.value || null,
              sudoPassword
            }
          : {
              arch: bundleArch.value || null,
              engineVersion: bundleOptions.version.value || null
            },
        (event) => {
          autoInstallMessage.value = event?.message || '';
          const total = Number(event?.total) || 0;
          const downloaded = Number(event?.downloaded) || 0;
          if (total > 0) {
            autoInstallPercent.value = Math.min(99, Math.round((downloaded / total) * 100));
          }
        }
      );

    let response = await runInstall(null);
    const firstFailed = (response?.steps || []).find((step) => step.status === 'failed');
    const firstErr = firstFailed?.message || response?.errorMessage || '';
    if (!response?.success && isRemote.value && /sudo|root 权限/i.test(firstErr)) {
      try {
        const { value } = await ElMessageBox.prompt(
          `目标主机当前用户（${remoteUser}）需要 sudo 密码才能安装 Docker。请输入该用户的登录密码继续安装：`,
          '输入 sudo 密码',
          {
            inputType: 'password',
            inputPlaceholder: '请输入 sudo 密码',
            confirmButtonText: '继续安装',
            cancelButtonText: '取消'
          }
        );
        if (value) {
          autoInstallSteps.value = [];
          autoInstallMessage.value = '正在使用 sudo 权限安装 Docker 与 Compose';
          response = await runInstall(value);
        }
      } catch {
        // 用户取消输入密码
      }
    }
    autoInstallSteps.value = response?.steps || [];
    if (!response?.success) {
      const failed = (response?.steps || []).find((step) => step.status === 'failed');
      ElMessage.error(failed?.message || response?.errorMessage || 'Docker 安装未完成');
      return;
    }
    autoInstallPercent.value = 100;
    autoInstallMessage.value = '安装完成，正在重新检查';
    ElMessage.success('Docker 与 Compose 安装完成');
    await fetchEnv();
  } catch (e) {
    ElMessage.error(`Docker 安装失败: ${errorText(e)}`);
  } finally {
    autoInstalling.value = false;
  }
};

watch(
  () => props.host?.id,
  () => {
    env.value = null;
    fetchEnv();
  },
  { immediate: true }
);
</script>

<style scoped>
.read-error { margin-bottom: 20px; }

.metrics-grid {
  display: grid;
  grid-template-columns: repeat(4, minmax(0, 1fr));
  gap: 16px;
  margin-bottom: 20px;
}

.metric-box {
  padding: 18px 20px;
  display: flex;
  align-items: flex-start;
  gap: 14px;
  min-width: 0;
  transition: border-color 0.18s ease, box-shadow 0.18s ease, transform 0.18s ease;
}

.metric-box:hover {
  border-color: var(--brand-border);
  box-shadow: var(--shadow-card-hover);
  transform: translateY(-1px);
}

.info {
  min-width: 0;
}

.metric-box .label {
  font-size: 11.5px;
  font-weight: 500;
  color: var(--text-muted);
}

.metric-box .value {
  margin: 6px 0 4px;
  font-size: 17px;
  font-weight: 650;
  color: var(--text-main);
  line-height: 1.35;
  letter-spacing: -0.01em;
  overflow-wrap: anywhere;
}

.metric-box .sub {
  font-size: 11px;
  line-height: 1.5;
  color: var(--text-muted);
}

.section-card {
  padding: 22px 24px;
  margin-bottom: 20px;
}

.card-title-bar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 16px;
  margin-bottom: 16px;
}

.card-title-bar h3 {
  font-size: 15px;
  font-weight: 650;
  color: var(--text-main);
}

.card-title-bar .hint {
  font-size: 12px;
  color: var(--text-muted);
}

.docker-details {
  display: flex;
  flex-direction: column;
  gap: 10px;
  font-size: 13px;
}

.detail-row {
  display: flex;
  align-items: baseline;
  gap: 12px;
}

.detail-row .k {
  width: 140px;
  flex: none;
  font-size: 12.5px;
  color: var(--text-muted);
}

.detail-row .v {
  color: var(--text-main);
  font-family: ui-monospace, "SFMono-Regular", Menlo, Monaco, Consolas, monospace;
  font-size: 12px;
  background: var(--surface-muted);
  padding: 1px 7px;
  border-radius: var(--radius-xs);
  border: 1px solid var(--border-subtle);
  word-break: break-all;
}

.install-prompt {
  margin-top: 16px;
}

.install-action {
  margin-top: 14px;
  display: flex;
  gap: 10px;
  flex-wrap: wrap;
}

.bundle-select {
  width: 290px;
}

.install-progress {
  margin-top: 14px;
}

.install-steps {
  margin: 14px 0 0;
  padding: 0;
  list-style: none;
  display: flex;
  flex-direction: column;
  gap: 8px;
  font-size: 12.5px;
  color: var(--text-secondary);
}

.install-steps li {
  display: flex;
  align-items: flex-start;
  gap: 8px;
}

.issues-list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.issue-item {
  display: flex;
  align-items: flex-start;
  gap: 10px;
  font-size: 12.5px;
  line-height: 1.5;
  color: var(--warning-color);
  background: var(--warning-soft);
  border: 1px solid rgba(245, 158, 11, 0.2);
  border-radius: var(--radius-sm);
  padding: 10px 14px;
}

.issue-icon {
  margin-top: 2px;
  flex: none;
  font-size: 15px;
}

.header-actions {
  display: flex;
  flex: none;
  gap: 10px;
}

.host-summary {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.summary-title {
  font-size: 16px;
  font-weight: 650;
  color: var(--text-main);
}

.summary-tags {
  display: flex;
  gap: 8px;
}

.summary-grid {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 4px;
}

@media (max-width: 1100px) {
  .metrics-grid {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }
}
</style>
