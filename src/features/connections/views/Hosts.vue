<template>
  <div class="page-view hosts-view">
    <div class="page-header">
      <div>
        <h2 class="page-title">主机管理</h2>
        <p class="page-subtitle">集中保存本机与远程服务器目标，部署、更新和诊断共用当前主机</p>
      </div>
      <div class="header-actions">
        <el-button @click="$emit('go-credentials')">管理凭证</el-button>
      </div>
    </div>

    <div class="card-surface hosts-card">
      <div class="card-title-bar">
        <div>
          <h3>目标主机</h3>
          <p class="card-subtitle">当前项目的主机决定部署、更新、监控与日志诊断在本机还是远程服务器执行</p>
        </div>
        <el-tag size="small" effect="plain">{{ hosts.length }} 台主机</el-tag>
      </div>

      <el-alert
        v-if="connectionInventory.error"
        :title="connectionInventory.error"
        type="error"
        :closable="false"
        show-icon
        class="page-alert"
      />

      <div v-if="hosts.length" class="host-list">
        <article
          v-for="row in hosts"
          :key="row.id"
          class="host-card"
        >
          <div class="host-head">
            <span class="host-tile">
              <el-icon><Monitor v-if="isLocalHost(row)" /><Connection v-else /></el-icon>
            </span>
            <div class="host-ident">
              <div class="host-name-line">
                <span class="host-name">{{ row.name }}</span>
                <el-tag v-if="isLocalHost(row)" size="small" type="info" effect="plain">本机</el-tag>
              </div>
              <span v-if="row.notes" class="host-notes">{{ row.notes }}</span>
            </div>
          </div>

          <div class="host-body">
            <template v-if="isLocalHost(row)">
              <div class="info-row">
                <span class="k">目标位置</span>
                <span class="v">当前电脑</span>
              </div>
              <div class="info-row">
                <span class="k">连接方式</span>
                <span class="v">本机直接执行</span>
              </div>
            </template>
            <template v-else>
              <div class="info-row">
                <span class="k">SSH 地址</span>
                <span class="v code">{{ row.address }}:{{ row.port }}</span>
              </div>
              <div class="info-row">
                <span class="k">登录凭证</span>
                <div class="v credential-value">
                  <span>{{ credentialLabel(row.credentialId) }}</span>
                  <span class="credential-key">{{ credentialKeyText(row.credentialId) }}</span>
                </div>
              </div>
            </template>
            <div class="info-row">
              <span class="k">更新于</span>
              <span class="v muted">{{ formatShortTimestamp(row.updatedAt) }}</span>
            </div>
          </div>

          <div class="host-foot">
            <div class="foot-actions">
              <el-button size="small" text type="primary" @click="$emit('view-status', row)">状态</el-button>
              <el-button
                v-if="!isLocalHost(row)"
                size="small"
                text
                :loading="busyKey === `test:${row.id}`"
                @click="testHost(row)"
              >测试连接</el-button>
              <el-button
                v-if="!isLocalHost(row)"
                size="small"
                text
                :loading="busyKey === `setup:${row.id}`"
                @click="setupAccess(row)"
              >配置免密</el-button>
              <el-button size="small" text @click="openEdit(row)">编辑</el-button>
              <el-button size="small" text type="danger" @click="remove(row)">删除</el-button>
            </div>
          </div>
        </article>
      </div>

      <div v-else class="empty-state">
        <span class="icon-tile neutral"><el-icon><Monitor /></el-icon></span>
        <span class="empty-title">还没有保存的主机</span>
        <span class="empty-hint">可添加本机（当前电脑）或通过 SSH 连接局域网服务器，保存后用于部署、更新、监控和日志诊断。</span>
      </div>

      <div class="card-actions">
        <el-button type="primary" @click="openCreate">
          <el-icon><Plus /></el-icon>
          <span>新增主机</span>
        </el-button>
        <el-button :loading="connectionInventory.loading" @click="load">
          <el-icon><Refresh /></el-icon>
          <span>刷新</span>
        </el-button>
      </div>
    </div>

    <HostEditor
      v-model="editorVisible"
      :host="editing"
      :credentials="credentials"
      :hosts="hosts"
      @saved="load"
    />

    <el-dialog v-model="resultVisible" :title="resultTitle" width="560px">
      <div class="result-body" :class="resultOk ? 'success' : 'failure'">
        <el-icon><CircleCheck v-if="resultOk" /><CircleClose v-else /></el-icon>
        <pre>{{ resultMessage }}</pre>
      </div>
      <p v-if="resultPublicKey" class="field-hint">
        复制公钥后追加到目标机的 ~/.ssh/authorized_keys。Windows 自动下发失败时会自动复制公钥，可手动添加一次。
      </p>
      <template #footer>
        <el-button v-if="resultPublicKey" @click="copyPublicKey">复制公钥</el-button>
        <el-button type="primary" @click="resultVisible = false">知道了</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<script setup>
import { computed, onMounted, ref } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import { CircleCheck, CircleClose, Connection, Monitor, Plus, Refresh } from '@element-plus/icons-vue';
import HostEditor from '../components/HostEditor.vue';
import {
  applyConnectionInventory,
  connectionInventory,
  credentialById,
  credentialLabel,
  isLocalHost,
  refreshConnectionInventory,
  reloadProjectState
} from '../state.js';
import { projectState } from '../../../config/project.js';
import {
  deleteManagedHost,
  setupManagedHostAccess,
  testManagedHostConnection
} from '../../../api/tauri.js';
import { errorText } from '../../../shared/errors.js';
import { formatShortTimestamp } from '../../../shared/format.js';

defineEmits(['go-credentials', 'view-status']);

const editorVisible = ref(false);
const editing = ref(null);
const busyKey = ref('');
const resultVisible = ref(false);
const resultTitle = ref('');
const resultMessage = ref('');
const resultOk = ref(false);
const resultPublicKey = computed(() => {
  const match = String(resultMessage.value).match(
    /(?:^|\n)(ssh-(?:ed25519|rsa)\s+[A-Za-z0-9+/=]+(?:\s+[^\n]+)?)/
  );
  return match ? match[1].trim() : '';
});

async function copyPublicKey() {
  if (!resultPublicKey.value) return;
  try {
    await navigator.clipboard.writeText(resultPublicKey.value);
    ElMessage.success('公钥已复制');
  } catch {
    ElMessage.error('复制失败，请手动选择公钥');
  }
}


const hosts = computed(() => connectionInventory.hosts);
const projectHostId = computed(() => projectState.project?.hostId || '');
const credentials = computed(() => connectionInventory.credentials);

function credentialKeyText(credentialId) {
  const credential = credentialById(credentialId);
  if (!credential) return '凭证不可用';
  return credential.privateKeyPath || '自动选择默认密钥';
}

async function load() {
  try {
    await refreshConnectionInventory();
  } catch (error) {
    ElMessage.error(errorText(error));
  }
}

function openCreate() {
  editing.value = null;
  editorVisible.value = true;
}

function openEdit(row) {
  editing.value = row;
  editorVisible.value = true;
}

function showResult(title, message, success) {
  resultTitle.value = title;
  resultMessage.value = message;
  resultOk.value = success;
  resultVisible.value = true;
  const key = resultPublicKey.value;
  if (!key) return;
  navigator.clipboard.writeText(key).then(
    () => ElMessage.success('公钥已自动复制，可直接粘贴到目标机'),
    () => {}
  );
}

async function testHost(row) {
  busyKey.value = `test:${row.id}`;
  try {
    const result = await testManagedHostConnection(row.id);
    showResult(
      result.success ? '连接正常' : '连接失败',
      result.message,
      result.success
    );
  } catch (error) {
    showResult('连接失败', errorText(error), false);
  } finally {
    busyKey.value = '';
  }
}

async function setupAccess(row) {
  let overridePassword = null;
  const cred = credentialById(row.credentialId);
  if (cred && !cred.hasPassword) {
    try {
      const { value } = await ElMessageBox.prompt(
        `当前凭证「${cred.name}（${cred.username}）」尚未保存初始密码。请输入目标主机登录密码以自动下发公钥，或留空直接查看公钥手动配置。`,
        '配置免密登录',
        {
          inputType: 'password',
          inputPlaceholder: '输入登录密码（留空则仅生成并显示公钥）',
          confirmButtonText: '继续配置',
          cancelButtonText: '取消'
        }
      );
      overridePassword = value || null;
    } catch {
      return;
    }
  }
  busyKey.value = `setup:${row.id}`;
  try {
    const result = await setupManagedHostAccess(row.id, overridePassword);
    showResult(
      result.success ? '免密登录已就绪' : '免密配置未完成',
      result.message,
      result.success
    );
  } catch (error) {
    showResult('免密配置未完成', errorText(error), false);
  } finally {
    busyKey.value = '';
  }
}

async function remove(row) {
  const inUse = row.id === projectHostId.value;
  const impact = inUse
    ? `该主机正被当前项目「${projectState.project?.name || ''}」使用，删除后需要为项目重新选择主机。`
    : '不会影响已部署的服务和现有项目记录。';
  try {
    await ElMessageBox.confirm(
      `确认删除主机「${row.name}」？\n\n${impact}`,
      '删除主机',
      { type: 'warning', confirmButtonText: '删除', cancelButtonText: '取消' }
    );
  } catch {
    return;
  }
  try {
    const inventory = await deleteManagedHost(row.id);
    applyConnectionInventory(inventory);
    await reloadProjectState();
    ElMessage.success('主机已删除');
  } catch (error) {
    ElMessage.error(errorText(error));
  }
}

onMounted(load);
</script>

<style scoped>
.hosts-card {
  padding: 22px 24px;
}

.page-alert {
  margin-bottom: 16px;
}

.host-list {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(340px, 1fr));
  gap: 16px;
}

.host-card {
  display: flex;
  flex-direction: column;
  overflow: hidden;
  background: var(--panel-bg);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-card);
  transition: border-color 0.18s ease, box-shadow 0.18s ease, transform 0.18s ease;
}

.host-card:hover {
  border-color: var(--brand-border);
  box-shadow: var(--shadow-card-hover);
  transform: translateY(-1px);
}

.host-head {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 16px 18px 14px;
  border-bottom: 1px solid var(--border-subtle);
}

.host-tile {
  width: 34px;
  height: 34px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex: none;
  border-radius: var(--radius-sm);
  color: var(--primary-color);
  background: var(--primary-soft);
  font-size: 16px;
}

.host-ident {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-width: 0;
  gap: 2px;
}

.host-name-line {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.host-name {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text-main);
  overflow-wrap: anywhere;
}

.host-notes {
  color: var(--text-muted);
  font-size: 11.5px;
  line-height: 1.45;
  overflow-wrap: anywhere;
}

.host-body {
  display: flex;
  flex-direction: column;
  gap: 9px;
  padding: 14px 18px;
  font-size: 12px;
}

.info-row {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 14px;
}

.info-row .k {
  flex: none;
  color: var(--text-muted);
  font-size: 12px;
}

.info-row .v {
  min-width: 0;
  text-align: right;
  color: var(--text-main);
  overflow-wrap: anywhere;
}

.info-row .v.code {
  font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
  font-size: 11px;
  color: var(--text-secondary);
  background: var(--surface-muted);
  padding: 1px 6px;
  border-radius: var(--radius-xs);
  border: 1px solid var(--border-subtle);
}

.info-row .v.muted {
  color: var(--text-muted);
}

.credential-value {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 3px;
}

.credential-key {
  color: var(--text-muted);
  font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
  font-size: 10.5px;
  background: var(--surface-muted);
  padding: 1px 5px;
  border-radius: var(--radius-xs);
  overflow-wrap: anywhere;
}

.host-foot {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  min-height: 44px;
  margin-top: auto;
  padding: 8px 14px 8px 18px;
  border-top: 1px solid var(--border-subtle);
  background: var(--panel-subtle);
}

.foot-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 4px;
  flex-wrap: wrap;
  margin-left: auto;
}

.foot-actions :deep(.el-button + .el-button) {
  margin-left: 0;
}

.card-actions {
  display: flex;
  align-items: center;
  gap: 10px;
  margin-top: 18px;
}

.result-body {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  padding: 14px 16px;
  border-radius: var(--radius-sm);
  background: var(--panel-subtle);
  border: 1px solid var(--border-color);
}

.result-body .el-icon {
  flex: none;
  margin-top: 2px;
  font-size: 18px;
}

.result-body.success {
  background: var(--success-soft);
  border-color: rgba(34, 197, 94, 0.25);
}

.result-body.success .el-icon {
  color: var(--success-color);
}

.result-body.failure {
  background: var(--danger-soft);
  border-color: rgba(239, 68, 68, 0.25);
}

.result-body.failure .el-icon {
  color: var(--danger-color);
}

.result-body pre {
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font-family: inherit;
  font-size: 12.5px;
  line-height: 1.6;
  color: var(--text-main);
}
</style>