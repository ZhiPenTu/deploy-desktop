<template>
  <div class="card-surface settings-card">
    <div class="card-title-bar">
      <div>
        <h3>项目</h3>
        <p class="hint">每个项目对应一台主机、一个部署目录和一个制品源</p>
      </div>
      <el-tag v-if="projects.length" size="small" effect="plain">{{ projects.length }} 个项目</el-tag>
    </div>

    <div v-if="projects.length" class="project-grid">
      <article v-for="row in projects" :key="row.id" class="project-card">
        <header class="project-head">
          <div class="project-ident">
            <h4 class="project-name">{{ row.name }}</h4>
            <div class="project-tags">
              <el-tag v-if="row.product" size="small" effect="plain">{{ row.product }}</el-tag>
            </div>
          </div>
          <span v-if="row.lastVersion" class="bundle-version" :title="`交付包版本 ${row.lastVersion}`">
            {{ row.lastVersion }}
          </span>
          <span v-else class="bundle-version muted-text">未绑定交付包</span>
        </header>

        <dl class="project-meta">
          <div class="meta-row">
            <dt>目标主机</dt>
            <dd>{{ hostText(row.hostId) }}</dd>
          </div>
          <div class="meta-row">
            <dt>部署目录</dt>
            <dd class="mono-text" :title="row.installDir">{{ row.installDir }}</dd>
          </div>
          <div class="meta-row">
            <dt>制品源</dt>
            <dd :class="sourceText(row.sourceId) ? '' : 'muted-text'">{{ sourceText(row.sourceId) || '未指定' }}</dd>
          </div>
        </dl>

        <footer class="project-foot">
          <el-button type="primary" size="small" :aria-label="`部署 ${row.name}`" @click="deploy(row)">
            部署
          </el-button>
          <el-button size="small" :aria-label="`监控 ${row.name}`" @click="inspect(row, 'dashboard')">
            <el-icon><Monitor /></el-icon>
            <span>监控</span>
          </el-button>
          <el-button size="small" :aria-label="`日志 ${row.name}`" @click="inspect(row, 'logs')">
            <el-icon><Document /></el-icon>
            <span>日志</span>
          </el-button>
          <span class="foot-spacer"></span>
          <el-button
            v-if="isLocalHost(row.hostId)"
            link
            type="primary"
            :aria-label="`打开部署目录 ${row.name}`"
            @click="openDirectory(row)"
          >
            打开目录
          </el-button>
          <el-button link type="primary" :aria-label="`环境变量 ${row.name}`" @click="openEnv(row)">
            环境变量
          </el-button>
          <el-button link type="primary" :aria-label="`编辑 ${row.name}`" @click="openEdit(row)">编辑</el-button>
          <el-button link type="danger" :aria-label="`删除 ${row.name}`" @click="remove(row)">删除</el-button>
        </footer>
      </article>
    </div>

    <div v-else class="empty-state">
      <span class="icon-tile neutral"><el-icon><FolderOpened /></el-icon></span>
      <span class="empty-title">还没有项目</span>
      <span class="empty-hint">
        新建项目后填写目标主机与部署目录，再在制品与离线包选择交付包，即可开始部署。
      </span>
    </div>

    <div class="card-actions">
      <el-button type="primary" @click="openCreate">
        <el-icon><Plus /></el-icon>
        <span>新建项目</span>
      </el-button>
      <el-button :loading="loading" @click="load">
        <el-icon><Refresh /></el-icon>
        <span>刷新</span>
      </el-button>
    </div>
  </div>

  <el-dialog
    v-model="editorVisible"
    :title="editingId ? '编辑项目' : '新建项目'"
    width="520px"
    :close-on-click-modal="false"
  >
    <el-form label-width="96px" @submit.prevent>
      <el-form-item label="项目名称">
        <el-input v-model="form.name" placeholder="例如：生产环境" maxlength="60" />
      </el-form-item>
      <el-form-item label="目标主机">
        <el-select v-model="form.hostId" placeholder="请选择主机" class="full-width">
          <el-option
            v-for="host in hosts"
            :key="host.id"
            :value="host.id"
            :label="host.kind === 'local' ? '本机' : `${host.name}（${host.address}）`"
          />
        </el-select>
      </el-form-item>
      <el-form-item label="部署目录">
        <div class="dir-input-row">
          <el-input v-model="form.installDir" placeholder="例如：/opt/demo" />
          <el-button
            :loading="discovering"
            :disabled="!form.hostId"
            @click="scanHostDeployments"
          >
            扫描已有部署
          </el-button>
        </div>
      </el-form-item>
      <el-form-item v-if="discoveredError || discoveredLoaded" label="已有部署">
        <div class="discovered-panel">
          <p v-if="discoveredError" class="discovered-error">{{ discoveredError }}</p>
          <p v-else-if="!discoveredList.length" class="discovered-empty">
            未在所选主机检测到运行中的 Compose 部署，可直接填写新目录进行首次部署。
          </p>
          <div v-else class="discovered-list">
            <div
              v-for="item in discoveredList"
              :key="`${item.installDir}-${item.composeProject}`"
              class="discovered-item"
            >
              <div class="discovered-meta">
                <code class="mono-text">{{ item.installDir }}</code>
                <span class="discovered-sub">
                  {{ item.product || item.composeProject || '已有服务' }}
                  <template v-if="item.version"> · {{ item.version }}</template>
                  · {{ item.runningContainers }}/{{ item.totalContainers }} 个容器运行中
                </span>
              </div>
              <el-button size="small" type="primary" plain @click="applyDiscovered(item)">
                采用此目录
              </el-button>
            </div>
          </div>
        </div>
      </el-form-item>
      <el-form-item label="制品源">
        <el-select v-model="form.sourceId" placeholder="可选" clearable class="full-width">
          <el-option v-for="source in sources" :key="source.id" :value="source.id" :label="source.name" />
        </el-select>
      </el-form-item>
    </el-form>
    <div class="dialog-tip">
      部署目录是目标主机上的绝对路径，填写安装根目录（例如 /opt/demo）。交付包内的文件按包内声明写入该目录及其子目录，Compose 清单通常落在其下的 deploy 子目录。
    </div>
    <template #footer>
      <el-button @click="editorVisible = false">取消</el-button>
      <el-button type="primary" :loading="saving" @click="save">保存</el-button>
    </template>
  </el-dialog>

  <el-dialog
    v-model="envVisible"
    :title="`环境变量 · ${envProjectName}`"
    width="640px"
    :close-on-click-modal="false"
  >
    <p class="dialog-tip">
      保存后，本机部署会写入部署目录的 .env；远程部署会先上传到目标部署目录的 .env。未在本机保存时，更新部署会保留目标机已有的 .env。内容不会显示在部署日志中。
    </p>
    <div class="env-toolbar">
      <el-button
        size="small"
        :loading="envFetching"
        :disabled="envLoading || envSaving"
        @click="fetchEnvFromTarget"
      >
        从目标机读取当前配置
      </el-button>
    </div>
    <el-input
      v-model="envContent"
      class="env-editor"
      type="textarea"
      :rows="14"
      :disabled="envLoading"
      placeholder="每行一个 KEY=VALUE，例如 DB_PASSWORD=..."
    />
    <template #footer>
      <el-button @click="envVisible = false">取消</el-button>
      <el-button type="primary" :loading="envSaving" :disabled="envLoading" @click="saveEnv">保存</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, onMounted, reactive, ref, watch } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import { Document, FolderOpened, Monitor, Plus, Refresh } from '@element-plus/icons-vue';
import {
  createProject,
  deleteProject,
  discoverHostDeployments,
  fetchProjectEnvFromTarget,
  getProjectEnv,
  listArtifactSources,
  openLocalDirectory,
  saveProjectEnv,
  updateProject
} from '../../../api/tauri.js';
import { projectState } from '../../../config/project.js';
import {
  connectionInventory,
  refreshConnectionInventory,
  reloadProjectState
} from '../../connections/state.js';
import { errorText } from '../../../shared/errors.js';

const emit = defineEmits(['deploy', 'inspect']);

const loading = ref(false);
const saving = ref(false);
const editorVisible = ref(false);
const editingId = ref('');
const sources = ref([]);
const envVisible = ref(false);
const envSaving = ref(false);
const envLoading = ref(false);
const envFetching = ref(false);
const envRequest = ref(0);
const envProjectId = ref('');
const envProjectName = ref('');
const envContent = ref('');
const discovering = ref(false);
const discoveredLoaded = ref(false);
const discoveredError = ref('');
const discoveredList = ref([]);

const form = reactive({
  name: '',
  hostId: '',
  installDir: '',
  sourceId: ''
});

const projects = computed(() => projectState.projects || []);
const hosts = computed(() => connectionInventory.hosts || []);

function hostText(hostId) {
  const host = hosts.value.find((item) => item.id === hostId);
  if (!host) return '未指定主机';
  if (host.kind === 'local') return '本机';
  return `${host.name}（${host.address}:${host.port}）`;
}

function sourceText(sourceId) {
  if (!sourceId) return '';
  const source = sources.value.find((item) => item.id === sourceId);
  return source?.name || '';
}

function isLocalHost(hostId) {
  return hosts.value.find((item) => item.id === hostId)?.kind === 'local';
}

async function openDirectory(row) {
  try {
    await openLocalDirectory(row.installDir);
  } catch (error) {
    ElMessage.error(errorText(error));
  }
}

async function openEnv(row) {
  const request = envRequest.value + 1;
  envRequest.value = request;
  envProjectId.value = row.id;
  envProjectName.value = row.name;
  envContent.value = '';
  envVisible.value = true;
  envLoading.value = true;
  try {
    const content = await getProjectEnv(row.id);
    if (request !== envRequest.value) return;
    envContent.value = content;
  } catch (error) {
    if (request !== envRequest.value) return;
    envVisible.value = false;
    ElMessage.error(errorText(error));
  } finally {
    if (request === envRequest.value) envLoading.value = false;
  }
}

async function saveEnv() {
  if (envLoading.value || envSaving.value) return;
  envSaving.value = true;
  try {
    await saveProjectEnv(envProjectId.value, envContent.value);
    envVisible.value = false;
    ElMessage.success('环境变量已保存');
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    envSaving.value = false;
  }
}

async function fetchEnvFromTarget() {
  if (envFetching.value || envLoading.value || !envProjectId.value) return;
  if (envContent.value.trim()) {
    try {
      await ElMessageBox.confirm(
        '读取目标机当前 .env 将替换编辑器中的内容（点击保存后才会写入本机），是否继续？',
        '读取目标机环境变量',
        { type: 'warning', confirmButtonText: '继续读取', cancelButtonText: '取消' }
      );
    } catch {
      return;
    }
  }
  envFetching.value = true;
  try {
    const content = await fetchProjectEnvFromTarget(envProjectId.value);
    envContent.value = content;
    ElMessage.success('已读取目标机当前环境变量，请确认后点击保存');
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    envFetching.value = false;
  }
}

function resetDiscovery() {
  discovering.value = false;
  discoveredLoaded.value = false;
  discoveredError.value = '';
  discoveredList.value = [];
}

async function scanHostDeployments() {
  if (!form.hostId || discovering.value) return;
  discovering.value = true;
  discoveredError.value = '';
  discoveredLoaded.value = false;
  try {
    discoveredList.value = await discoverHostDeployments(form.hostId);
    discoveredLoaded.value = true;
  } catch (error) {
    discoveredList.value = [];
    discoveredError.value = errorText(error);
  } finally {
    discovering.value = false;
  }
}

function applyDiscovered(item) {
  form.installDir = item.installDir;
  if (!form.name.trim()) {
    form.name = item.product || item.composeProject || '已有项目';
  }
  ElMessage.success(`已采用部署目录：${item.installDir}`);
}

function defaultInstallDirForHost(hostId) {
  const isWindows =
    typeof navigator !== 'undefined' && /win/i.test(navigator.userAgent || navigator.platform || '');
  return isWindows && isLocalHost(hostId) ? 'C:\\deploy\\demo' : '/opt/demo';
}

watch(
  () => form.hostId,
  (nextHostId) => {
    resetDiscovery();
    if (!editingId.value && (form.installDir === '/opt/demo' || form.installDir === 'C:\\deploy\\demo')) {
      form.installDir = defaultInstallDirForHost(nextHostId);
    }
  }
);

async function load() {
  loading.value = true;
  try {
    await Promise.all([reloadProjectState(), refreshConnectionInventory()]);
    try {
      sources.value = await listArtifactSources();
    } catch {
      sources.value = [];
    }
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    loading.value = false;
  }
}

function openCreate() {
  editingId.value = '';
  resetDiscovery();
  const firstLocal = hosts.value.find((item) => item.kind === 'local');
  const defaultHost = firstLocal || hosts.value[0];
  const hostId = defaultHost?.id || '';
  Object.assign(form, {
    name: '',
    hostId,
    installDir: defaultInstallDirForHost(hostId),
    sourceId: sources.value[0]?.id || ''
  });
  editorVisible.value = true;
}

function openEdit(row) {
  editingId.value = row.id;
  resetDiscovery();
  Object.assign(form, {
    name: row.name,
    hostId: row.hostId,
    installDir: row.installDir,
    sourceId: row.sourceId || ''
  });
  editorVisible.value = true;
}

async function save() {
  if (!form.name.trim()) {
    ElMessage.warning('请填写项目名称');
    return;
  }
  if (!form.hostId) {
    ElMessage.warning('请选择目标主机');
    return;
  }
  if (!form.installDir.trim()) {
    ElMessage.warning('请填写部署目录');
    return;
  }
  saving.value = true;
  try {
    const input = {
      id: editingId.value,
      name: form.name.trim(),
      hostId: form.hostId,
      installDir: form.installDir.trim(),
      sourceId: form.sourceId || ''
    };
    if (editingId.value) {
      await updateProject(input);
    } else {
      await createProject(input);
    }
    await reloadProjectState();
    editorVisible.value = false;
    ElMessage.success(editingId.value ? '项目已更新' : '项目已创建');
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    saving.value = false;
  }
}

function deploy(row) {
  emit('deploy', row.id);
}

function inspect(row, tab) {
  emit('inspect', { id: row.id, tab });
}

async function remove(row) {
  try {
    await ElMessageBox.confirm(
      `确认删除项目「${row.name}」？\n\n只移除这条记录，已下载的交付包与目标机上的文件不会被删除。`,
      '删除项目',
      { type: 'warning', confirmButtonText: '删除', cancelButtonText: '取消' }
    );
  } catch {
    return;
  }
  try {
    await deleteProject(row.id);
    await reloadProjectState();
    ElMessage.success('项目已删除');
  } catch (error) {
    ElMessage.error(errorText(error));
  }
}

onMounted(load);
</script>

<style scoped>
.settings-card {
  padding: 22px 24px;
  margin-bottom: 18px;
}

.dir-input-row {
  display: flex;
  gap: 8px;
  width: 100%;
}

.discovered-panel {
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  background: var(--panel-subtle);
}

.discovered-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.discovered-item {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.discovered-meta {
  display: flex;
  flex-direction: column;
  min-width: 0;
  gap: 2px;
}

.discovered-sub {
  font-size: 12px;
  color: var(--text-muted);
}

.discovered-empty {
  margin: 0;
  font-size: 12px;
  color: var(--text-muted);
}

.discovered-error {
  margin: 0;
  font-size: 12px;
  color: var(--el-color-danger);
}

.env-toolbar {
  display: flex;
  justify-content: flex-end;
  margin: 10px 0 8px;
}

.card-title-bar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 14px;
  margin-bottom: 18px;
}

.card-title-bar h3 {
  font-size: 15px;
  font-weight: 600;
  color: var(--text-main);
}

.card-title-bar .hint {
  font-size: 12px;
  color: var(--text-muted);
}

.project-grid {
  display: grid;
  grid-template-columns: repeat(auto-fill, minmax(360px, 1fr));
  gap: 16px;
}

.project-card {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 18px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  background: var(--panel-bg);
  box-shadow: var(--shadow-card);
  transition: border-color 0.18s ease, box-shadow 0.18s ease, transform 0.18s ease;
}

.project-card:hover {
  border-color: var(--brand-border);
  box-shadow: var(--shadow-card-hover);
  transform: translateY(-1px);
}

.project-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.project-ident {
  min-width: 0;
}

.project-name {
  font-size: 15px;
  font-weight: 600;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.project-tags {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
  margin-top: 6px;
}

.bundle-version {
  flex: none;
  max-width: 48%;
  font-size: 11px;
  font-family: ui-monospace, "SFMono-Regular", Menlo, Consolas, monospace;
  color: var(--primary-color);
  background: var(--primary-soft);
  border: 1px solid rgba(51, 92, 255, 0.18);
  padding: 2px 7px;
  border-radius: var(--radius-xs);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.bundle-version.muted-text {
  color: var(--text-muted);
  background: var(--panel-subtle);
  border-color: var(--border-color);
}

.project-meta {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px 14px;
  border-radius: var(--radius-sm);
  background: var(--panel-subtle);
  border: 1px solid var(--border-subtle);
}

.meta-row {
  display: grid;
  grid-template-columns: 68px minmax(0, 1fr);
  align-items: baseline;
  gap: 10px;
  font-size: 12px;
}

.meta-row dt {
  color: var(--text-muted);
  font-size: 12px;
}

.meta-row dd {
  min-width: 0;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.meta-row dd.mono-text {
  font-size: 11.5px;
}

.project-foot {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: auto;
  padding-top: 14px;
  border-top: 1px solid var(--border-color);
}

.project-foot :deep(.el-button + .el-button) {
  margin-left: 0;
}

.foot-spacer {
  flex: 1;
}

.muted-text {
  color: var(--text-muted);
  font-size: 12px;
}

.full-width {
  width: 100%;
}

.card-actions {
  display: flex;
  align-items: center;
  gap: 10px;
  flex-wrap: wrap;
  margin-top: 18px;
}

.dialog-tip {
  margin: 6px 0 0;
  padding: 10px 14px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--text-muted);
  background: var(--panel-subtle);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
}

.env-editor :deep(.el-textarea__inner) {
  font-family: ui-monospace, "SFMono-Regular", Menlo, Monaco, Consolas, monospace;
  font-size: 12px;
  line-height: 1.6;
}
</style>
