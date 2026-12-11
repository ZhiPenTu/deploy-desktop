<template>
  <el-dialog
    :model-value="visible"
    title="准备 Docker 一体安装包"
    width="680px"
    append-to-body
    :close-on-click-modal="!busy"
    :close-on-press-escape="!busy"
    :show-close="!busy"
    @update:model-value="onVisibleChange"
    @closed="reset"
  >
    <div v-loading="loading" class="bundle-body">
      <el-alert
        v-if="loadError"
        :title="loadError"
        type="error"
        :closable="false"
        show-icon
      >
        <el-button size="small" @click="loadArchitectures">重新获取</el-button>
      </el-alert>

      <template v-else>
        <el-alert
          v-if="archWarning"
          :title="archWarning"
          type="warning"
          :closable="false"
          show-icon
        />
        <p class="bundle-hint">
          按目标主机架构下载 Docker 引擎与 Compose，并组装为可直接安装的离线包。包含 x86_64 与 ARM64，适用于
          systemd、SysV 以及开启了 SELinux 的国产 Linux。
        </p>

        <el-form label-width="96px" :disabled="busy">
          <el-form-item label="目标架构">
            <el-radio-group v-model="arch" @change="resetResult">
              <el-radio-button
                v-for="item in architectures"
                :key="item.arch"
                :value="item.arch"
              >
                {{ item.label }}
              </el-radio-button>
            </el-radio-group>
          </el-form-item>
          <el-form-item label="版本">
            <span class="version-text">{{ versionText }}</span>
          </el-form-item>
          <el-form-item label="保存位置">
            <div class="save-row">
              <el-input :model-value="savePath" readonly placeholder="下载时选择保存位置" />
              <el-button :disabled="busy" @click="pickSavePath">选择位置</el-button>
            </div>
          </el-form-item>
        </el-form>

        <el-progress
          v-if="busy || percent > 0"
          :percentage="percent"
          :status="result ? 'success' : undefined"
        />
        <p v-if="progressText" class="progress-text">{{ progressText }}</p>

        <el-alert
          v-if="downloadError"
          :title="downloadError"
          type="error"
          :closable="false"
          show-icon
        />

        <template v-if="result">
          <el-alert
            title="离线包已生成"
            :description="result.path"
            type="success"
            :closable="false"
            show-icon
          />
          <div class="result-grid">
            <span>文件大小</span>
            <strong>{{ formatSize(result.sizeBytes) }}</strong>
            <span>SHA-256</span>
            <strong class="mono">{{ result.sha256 }}</strong>
          </div>
          <template v-if="isRemote">
            <el-divider content-position="left">发送到目标主机</el-divider>
            <el-form label-width="96px" :disabled="uploading">
              <el-form-item label="远程目录">
                <el-input v-model="remoteDir" placeholder="例如 /opt/deploy-media" />
              </el-form-item>
            </el-form>
            <p class="bundle-hint">
              上传后会在该目录下解压出 docker-engine，可直接用于「安装并重新检测」。
            </p>
            <el-alert
              v-if="uploadResult"
              :title="uploadResult"
              type="success"
              :closable="false"
              show-icon
            />
            <div class="action-row">
              <el-button
                type="primary"
                :loading="uploading"
                :disabled="!remoteDir.trim()"
                @click="upload"
              >
                上传并解压
              </el-button>
              <el-button v-if="uploadResult" type="success" @click="installNow">
                立即安装
              </el-button>
            </div>
          </template>
          <el-button v-else type="success" @click="installNow">立即安装到本机</el-button>
        </template>
      </template>
    </div>

    <template #footer>
      <el-button :disabled="busy" @click="close">关闭</el-button>
      <el-button
        type="primary"
        :loading="busy"
        :disabled="loading || Boolean(loadError) || !arch"
        @click="download"
      >
        生成离线包
      </el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, ref, watch } from 'vue';
import { ElMessage } from 'element-plus';
import {
  downloadDockerBundle,
  listDockerBundleArchitectures,
  selectLocalSavePath,
  uploadDockerBundle
} from '../../../api/tauri.js';
import { errorText } from '../../../shared/errors.js';
import { formatSize } from '../../../shared/format.js';

const props = defineProps({
  visible: { type: Boolean, default: false },
  isRemote: { type: Boolean, default: false },
  host: { type: Object, default: null },
  user: { type: String, default: '' },
  keyPath: { type: String, default: '' },
  mediaDir: { type: String, default: '' },
  preferredArch: { type: String, default: '' }
});

const emit = defineEmits(['update:visible', 'uploaded', 'installed']);

const loading = ref(false);
const loadError = ref('');
const archWarning = ref('');
const architectures = ref([]);
const arch = ref('');
const savePath = ref('');
const downloadDir = ref('');
const downloading = ref(false);
const uploading = ref(false);
const downloadError = ref('');
const progressText = ref('');
const downloadedBytes = ref(0);
const totalBytes = ref(0);
const result = ref(null);
const remoteDir = ref('');
const uploadResult = ref('');

const busy = computed(() => downloading.value || uploading.value);

const selected = computed(
  () => architectures.value.find((item) => item.arch === arch.value) || null
);

const versionText = computed(() =>
  selected.value
    ? `Docker ${selected.value.version} / Compose ${selected.value.composeVersion}`
    : ''
);

const percent = computed(() => {
  if (result.value) return 100;
  if (!totalBytes.value) return 0;
  return Math.min(99, Math.round((downloadedBytes.value / totalBytes.value) * 100));
});

watch(
  () => props.visible,
  (visible) => {
    if (visible) loadArchitectures();
  }
);

async function loadArchitectures() {
  if (loading.value) return;
  loading.value = true;
  loadError.value = '';
  try {
    const response = await listDockerBundleArchitectures();
    architectures.value = response.architectures || [];
    downloadDir.value = response.downloadDir || '';
    const matched = pickArch(response);
    arch.value = matched || response.defaultArch || architectures.value[0]?.arch || '';
    archWarning.value =
      props.preferredArch && !matched
        ? `目标主机架构 ${props.preferredArch} 不在支持范围，仅提供 x86_64 与 aarch64 安装包`
        : '';
    remoteDir.value = props.mediaDir || '';
    resetResult();
  } catch (error) {
    loadError.value = errorText(error);
  } finally {
    loading.value = false;
  }
}

function pickArch(response) {
  const wanted = String(props.preferredArch || '')
    .toLowerCase()
    .replace(/^amd64$/, 'x86_64')
    .replace(/^arm64$/, 'aarch64');
  if (!wanted) return '';
  const match = (response.architectures || []).find((item) => item.arch === wanted);
  return match ? match.arch : '';
}

function resetResult() {
  result.value = null;
  uploadResult.value = '';
  downloadError.value = '';
  progressText.value = '';
  downloadedBytes.value = 0;
  totalBytes.value = 0;
}

function defaultSavePath() {
  if (!arch.value) return '';
  const base = downloadDir.value;
  const name = `docker-bundle-${arch.value}.tgz`;
  return base ? `${base}/${name}` : name;
}

async function pickSavePath() {
  try {
    const selectedPath = await selectLocalSavePath({
      title: '保存 Docker 一体安装包',
      defaultPath: savePath.value || defaultSavePath(),
      filters: [{ name: 'Docker 离线包', extensions: ['tgz'] }]
    });
    if (typeof selectedPath === 'string' && selectedPath) savePath.value = selectedPath;
  } catch (error) {
    ElMessage.error(errorText(error));
  }
}

async function download() {
  if (!arch.value || busy.value) return;
  if (!savePath.value) {
    await pickSavePath();
    if (!savePath.value) return;
  }
  downloading.value = true;
  resetResult();
  progressText.value = '正在下载 Docker 引擎与 Compose';
  try {
    const response = await downloadDockerBundle(arch.value, selected.value?.version || '', savePath.value, (event) => {
      if (event.stage === 'done') {
        progressText.value = '下载完成，正在生成离线包';
        return;
      }
      downloadedBytes.value = Number(event.downloaded) || 0;
      totalBytes.value = Number(event.total) || 0;
      const label = event.part === 'compose' ? 'Docker Compose' : 'Docker 引擎';
      progressText.value = totalBytes.value
        ? `正在下载 ${label} ${formatSize(downloadedBytes.value)} / ${formatSize(totalBytes.value)}`
        : `正在下载 ${label}`;
    });
    result.value = response;
    savePath.value = response.path;
    progressText.value = `离线包已生成，共 ${formatSize(response.sizeBytes)}`;
    ElMessage.success('Docker 一体安装包已生成');
  } catch (error) {
    downloadError.value = errorText(error);
    progressText.value = '';
  } finally {
    downloading.value = false;
  }
}

async function upload() {
  if (!result.value || !props.host || uploading.value) return;
  uploading.value = true;
  uploadResult.value = '';
  try {
    const remote = await uploadDockerBundle(
      props.host.address,
      props.host.port || 22,
      props.user || 'root',
      props.keyPath || null,
      result.value.path,
      remoteDir.value.trim()
    );
    uploadResult.value = `已上传并解压到 ${remote}`;
    emit('uploaded', remote);
    ElMessage.success('安装包已发送到目标主机');
  } catch (error) {
    downloadError.value = errorText(error);
  } finally {
    uploading.value = false;
  }
}

async function installNow() {
  if (!result.value || uploading.value) return;
  const target = props.isRemote ? remoteDir.value.trim() : result.value.path;
  if (!target) return;
  emit('update:visible', false);
  emit('installed', target);
}

function onVisibleChange(value) {
  if (!value && busy.value) return;
  emit('update:visible', value);
}

function close() {
  if (busy.value) return;
  emit('update:visible', false);
}

function reset() {
  if (busy.value) return;
  loading.value = false;
  loadError.value = '';
  archWarning.value = '';
  architectures.value = [];
  arch.value = '';
  savePath.value = '';
  downloadDir.value = '';
  remoteDir.value = '';
  resetResult();
}
</script>

<style scoped>
.bundle-body {
  display: flex;
  flex-direction: column;
  gap: 14px;
  min-height: 200px;
}

.bundle-hint {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12.5px;
  line-height: 1.7;
}

.version-text {
  color: var(--text-main);
  font-size: 12.5px;
}

.save-row {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
}

.save-row .el-input {
  flex: 1;
}

.progress-text {
  margin: 0;
  color: var(--text-secondary);
  font-size: 12.5px;
  line-height: 1.6;
}

.result-grid {
  display: grid;
  grid-template-columns: 88px 1fr;
  gap: 8px 12px;
  padding: 12px 14px;
  background: var(--panel-subtle);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  font-size: 12.5px;
}

.result-grid span {
  color: var(--text-muted);
}

.result-grid strong {
  color: var(--text-main);
  font-weight: 600;
  overflow-wrap: anywhere;
}

.mono {
  font-family: var(--font-mono, monospace);
  font-size: 12px;
}

.action-row {
  display: flex;
  gap: 10px;
}
</style>
