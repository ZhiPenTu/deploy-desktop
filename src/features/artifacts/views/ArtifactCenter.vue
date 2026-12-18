<template>
  <div class="page-view artifact-view">
    <div class="page-header">
      <div>
        <el-button v-if="activeSource" link class="back-button" @click="backToSources">
          <el-icon><ArrowLeft /></el-icon>
          <span>返回制品源列表</span>
        </el-button>
        <h2 class="page-title">{{ activeSource ? '制品列表' : '制品与离线包' }}</h2>
        <p class="page-subtitle">
          {{ activeSource
            ? `查看 ${activeSource.name} 的制品、版本号和下载状态`
            : '管理已配置的制品源，并查看本机已下载的离线交付包' }}
        </p>
      </div>
      <div class="header-actions">
        <template v-if="activeSource">
          <el-button @click="openArtifactFolder">
            <el-icon><FolderOpened /></el-icon>
            <span>打开文件夹</span>
          </el-button>
          <el-button :loading="refreshingActive" @click="refreshActive">
            <el-icon><Refresh /></el-icon>
            <span>刷新版本</span>
          </el-button>
        </template>
        <template v-else>
          <el-button @click="openArtifactFolder">
            <el-icon><FolderOpened /></el-icon>
            <span>打开文件夹</span>
          </el-button>
          <el-button :loading="loading || localBundlesLoading" @click="refreshOverview">
            <el-icon><Refresh /></el-icon>
            <span>刷新</span>
          </el-button>
          <el-button @click="goSourceSettings">前往设置</el-button>
        </template>
      </div>
    </div>

    <template v-if="!activeSource">
      <ArtifactSourceList
        :sources="sources"
        :loading="loading"
        @open-source="openSource"
        @refresh="loadSources"
        @go-settings="goSourceSettings"
      />

      <div class="card-surface local-bundles-card">
        <div class="card-title-bar">
          <div>
            <h3>本机离线交付包</h3>
            <span class="hint">
              共 {{ localBundles.length }} 个文件 · 合计 {{ formatSize(localBundlesTotalBytes) }}
            </span>
          </div>
          <div v-if="artifactDir" class="dir-meta">
            <code class="path-text">{{ artifactDir }}</code>
          </div>
        </div>

        <el-alert
          v-if="localBundlesError"
          :title="localBundlesError"
          type="warning"
          :closable="false"
          show-icon
          class="local-alert"
        />

        <el-table
          v-if="localBundles.length"
          v-loading="localBundlesLoading"
          :data="localBundles"
          row-key="archive"
          size="small"
          class="local-table"
        >
          <el-table-column label="名称" min-width="130" show-overflow-tooltip>
            <template #default="{ row }">
              <span>{{ row.product || row.label }}</span>
            </template>
          </el-table-column>
          <el-table-column prop="version" label="版本" min-width="115" show-overflow-tooltip />
          <el-table-column label="提交" width="95">
            <template #default="{ row }">
              <span v-if="row.commit" class="mono-text">{{ row.commit }}</span>
              <span v-else class="muted-text">－</span>
            </template>
          </el-table-column>
          <el-table-column label="来源" min-width="85" show-overflow-tooltip>
            <template #default="{ row }">
              <span :class="{ 'muted-text': !row.sourceName }">
                {{ row.sourceName || '本机下载' }}
              </span>
            </template>
          </el-table-column>
          <el-table-column label="大小" width="90">
            <template #default="{ row }">{{ formatSize(row.sizeBytes) }}</template>
          </el-table-column>
          <el-table-column label="修改时间" min-width="145">
            <template #default="{ row }">
              {{ row.modifiedMs ? formatTimestamp(row.modifiedMs) : '－' }}
            </template>
          </el-table-column>
          <el-table-column label="操作" width="104" align="right" fixed="right">
            <template #default="{ row }">
              <el-button
                size="small"
                type="primary"
                plain
                :loading="preparingArchive === row.archive"
                :disabled="Boolean(preparingArchive) && preparingArchive !== row.archive"
                @click="deployLocalArchive(row)"
              >
                用于部署
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <div v-else-if="!localBundlesLoading && !localBundlesError" class="empty-state">
          <span class="empty-title">暂无本机离线交付包</span>
          <span class="empty-hint">点击上方制品源查看并下载版本，或通过「USB 中转」读取交付包。</span>
        </div>
      </div>
    </template>

    <template v-else>
      <ArtifactSourceOverview
        :source="activeSource"
        :sources="sources"
        :active-source-id="activeSourceId"
        :removing="removingId === activeSource.id"
        :releases="releases"
        :releases-loading="releasesLoading"
        :has-more="hasMore"
        @switch-source="switchSource"
        @remove-local="removeLocal"
      />

      <ReleaseListPanel
        :releases="releases"
        :loading="releasesLoading"
        :error="releasesError"
        :has-more="hasMore"
        :loading-more="loadingMore"
        :source-type="activeSource.type"
        @refresh="loadReleases({ reset: true })"
        @go-settings="goSourceSettings"
        @load-more="loadMore"
        @show-detail="showReleaseDetail"
        @download="openRelease"
        @open-run="openRunUrl"
      />
    </template>

    <ReleaseDownloadDialog
      v-model:visible="releaseVisible"
      :release="release"
      :downloading="downloading"
      :progress="progress"
      :download-error="downloadError"
      :bundle="bundle"
      @download="download"
      @open-run="openRunUrl"
      @open-logs="openRuntimeLogs"
      @deploy="deployBundle"
    />

    <ReleaseDetailDialog
      v-model:visible="detailVisible"
      :release="detailRelease"
      :plan="detailPlan"
      :loading="detailLoading"
      :error="detailError"
      :target="remoteTarget"
      @closed="resetDetail"
      @open-run="openRunUrl"
      @deploy="deployLocalVersion"
      @download="downloadFromDetail"
    />
  </div>
</template>

<script setup>
import { computed, onMounted, reactive, ref } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import { ArrowLeft, FolderOpened, Refresh } from '@element-plus/icons-vue';
import ArtifactSourceList from '../components/ArtifactSourceList.vue';
import ArtifactSourceOverview from '../components/ArtifactSourceOverview.vue';
import ReleaseListPanel from '../components/ReleaseListPanel.vue';
import ReleaseDetailDialog from '../components/ReleaseDetailDialog.vue';
import ReleaseDownloadDialog from '../components/ReleaseDownloadDialog.vue';
import {
  deleteLocalBundle,
  downloadArtifact,
  getImageLibrarySettings,
  listArtifactReleases,
  listCachedArtifactReleases,
  listArtifactSources,
  listLocalArtifactBundles,
  inspectBundlePlan,
  openArtifactRunUrl,
  openLocalDirectory,
  prepareLocalArtifactBundle
} from '../../../api/tauri.js';
import { reloadProjectState } from '../../connections/state.js';
import { errorText } from '../../../shared/errors.js';
import { formatSize, formatTimestamp } from '../../../shared/format.js';
import {
  artifactSizeText,
  isDownloaded,
  isBundleDirInUse,
  localPath,
  releaseKey,
  versionText
} from '../domain/releases.js';

const props = defineProps({
  connection: {
    type: Object,
    required: true
  }
});

const emit = defineEmits(['go-wizard', 'go-settings']);

const sources = ref([]);
const loading = ref(false);
const refreshingActive = ref(false);
const removingId = ref('');
const activeSourceId = ref('');
const releases = ref([]);
const artifactDir = ref('');
const localBundles = ref([]);
const localBundlesLoading = ref(false);
const localBundlesError = ref('');
const preparingArchive = ref('');

const localBundlesTotalBytes = computed(() =>
  localBundles.value.reduce((sum, item) => sum + (Number(item?.sizeBytes) || 0), 0)
);

async function loadLocalBundles() {
  localBundlesLoading.value = true;
  localBundlesError.value = '';
  try {
    const [items, settings] = await Promise.all([
      listLocalArtifactBundles(),
      getImageLibrarySettings().catch(() => null)
    ]);
    localBundles.value = items || [];
    if (settings?.artifactDir) artifactDir.value = settings.artifactDir;
  } catch (error) {
    localBundlesError.value = errorText(error, '读取本机离线交付包失败，请重试。');
  } finally {
    localBundlesLoading.value = false;
  }
}

async function refreshOverview() {
  await Promise.all([loadSources(), loadLocalBundles()]);
}

async function deployLocalArchive(row) {
  if (!row?.archive || preparingArchive.value) return;
  preparingArchive.value = row.archive;
  try {
    const prepared = await prepareLocalArtifactBundle(row.archive);
    emit('go-wizard', {
      dir: prepared.dir,
      version: prepared.version || row.version,
      label: row.product || row.label
    });
    ElMessage.success('已准备交付包，请在部署向导中确认目标后执行部署');
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    preparingArchive.value = '';
  }
}

async function openArtifactFolder() {
  let targetDir = activeSource.value?.localCacheDir || artifactDir.value;
  if (!targetDir) {
    try {
      const settings = await getImageLibrarySettings();
      artifactDir.value = settings?.artifactDir || '';
      targetDir = artifactDir.value;
    } catch (error) {
      ElMessage.error(errorText(error));
      return;
    }
  }
  if (!targetDir) {
    ElMessage.warning('暂未检测到制品保存目录');
    return;
  }
  try {
    await openLocalDirectory(targetDir);
  } catch (error) {
    ElMessage.error(errorText(error, '无法打开文件夹，请先下载一次制品后再试。'));
  }
}
const releasesLoading = ref(false);
const releasesError = ref('');
const releasePage = ref(0);
const hasMore = ref(false);
const loadingMore = ref(false);
const releaseVisible = ref(false);
const release = ref(null);
const releaseSource = ref(null);
const downloading = ref(false);
const downloadError = ref('');
const bundle = ref(null);
const progress = reactive({ percent: 0, stage: '', phase: '' });
const detailVisible = ref(false);
const detailRelease = ref(null);
const detailPlan = ref(null);
const detailLoading = ref(false);
const detailError = ref('');
let releaseRequestId = 0;
let detailRequestId = 0;

const activeSource = computed(
  () => sources.value.find((item) => item.id === activeSourceId.value) || null
);
const remoteTarget = computed(() => {
  const connection = props.connection || {};
  if (connection.mode !== 'remote' || !connection.remoteHost) return null;
  return {
    host: connection.remoteHost,
    port: connection.remotePort,
    user: connection.remoteUser,
    keyPath: connection.remoteKey || null
  };
});

function isInUse(row) {
  const boundDir = String(props.connection.bundleDir || '').replaceAll('\\', '/');
  const cacheDir = String(row.localCacheDir || '').replaceAll('\\', '/');
  return isBundleDirInUse(boundDir, cacheDir);
}

async function showReleaseDetail(row) {
  detailRequestId += 1;
  detailRelease.value = row;
  detailVisible.value = true;
  await loadDetailPlan();
}

async function loadDetailPlan() {
  const dir = String(detailRelease.value?.localDir || '').trim();
  const requestId = ++detailRequestId;
  detailPlan.value = null;
  detailError.value = '';
  if (!dir) {
    detailLoading.value = false;
    return;
  }
  detailLoading.value = true;
  try {
    const result = await inspectBundlePlan(dir, remoteTarget.value);
    if (requestId !== detailRequestId) return;
    detailPlan.value = result;
  } catch (error) {
    if (requestId !== detailRequestId) return;
    detailError.value = errorText(error);
  } finally {
    if (requestId === detailRequestId) {
      detailLoading.value = false;
    }
  }
}

function resetDetail() {
  detailRequestId += 1;
  detailRelease.value = null;
  detailPlan.value = null;
  detailError.value = '';
  detailLoading.value = false;
}

function downloadFromDetail() {
  const row = detailRelease.value;
  if (row && openRelease(row)) detailVisible.value = false;
}

async function loadSources() {
  loading.value = true;
  try {
    sources.value = await listArtifactSources();
    if (activeSourceId.value && !activeSource.value) {
      activeSourceId.value = '';
    }
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    loading.value = false;
  }
}

async function loadReleases({ reset = false } = {}) {
  const source = activeSource.value;
  if (!source) return;
  const requestId = ++releaseRequestId;
  const sourceId = source.id;

  if (reset) {
    releasesLoading.value = true;
    releasesError.value = '';
  } else {
    loadingMore.value = true;
  }

  try {
    const nextPage = reset ? 1 : releasePage.value + 1;
    const result = await listArtifactReleases(sourceId, nextPage);
    if (requestId !== releaseRequestId || activeSourceId.value !== sourceId) return;

    if (reset) {
      releases.value = result.items || [];
    } else {
      const known = new Set(releases.value.map(releaseKey));
      const appended = (result.items || []).filter((item) => !known.has(releaseKey(item)));
      releases.value = [...releases.value, ...appended];
    }
    releasePage.value = result.page || nextPage;
    hasMore.value = Boolean(result.hasMore);
  } catch (error) {
    if (requestId !== releaseRequestId || activeSourceId.value !== sourceId) return;
    if (reset) {
      releasesError.value = errorText(error);
    } else {
      ElMessage.error(errorText(error));
    }
  } finally {
    if (requestId === releaseRequestId) {
      releasesLoading.value = false;
      loadingMore.value = false;
    }
  }
}

async function loadCachedReleases() {
  const source = activeSource.value;
  if (!source) return;
  const requestId = ++releaseRequestId;
  const sourceId = source.id;
  releasesLoading.value = true;
  try {
    const result = await listCachedArtifactReleases(sourceId);
    if (requestId !== releaseRequestId || activeSourceId.value !== sourceId) return;
    releases.value = result.items || [];
    releasePage.value = result.page || 1;
    hasMore.value = Boolean(result.hasMore);
  } catch {
    // 本地缓存不可读时继续请求在线列表，不在这里中断页面。
  }
}

async function openSource(row) {
  activeSourceId.value = row.id;
  releases.value = [];
  releasesError.value = '';
  releasePage.value = 0;
  hasMore.value = false;
  await loadCachedReleases();
  if (activeSourceId.value !== row.id) return;
  await loadReleases({ reset: true });
}

function backToSources() {
  releaseRequestId += 1;
  activeSourceId.value = '';
  releases.value = [];
  releasesError.value = '';
  releasesLoading.value = false;
  loadingMore.value = false;
  releasePage.value = 0;
  hasMore.value = false;
  loadLocalBundles();
}

function switchSource(id) {
  const source = sources.value.find((item) => item.id === id);
  if (source) openSource(source);
}

async function refreshActive() {
  refreshingActive.value = true;
  try {
    await loadSources();
    if (activeSource.value) {
      await loadCachedReleases();
      await loadReleases({ reset: true });
    }
  } finally {
    refreshingActive.value = false;
  }
}

function loadMore() {
  if (!hasMore.value || loadingMore.value) return;
  loadReleases({ reset: false });
}

async function removeLocal(row) {
  const inUse = isInUse(row);
  const cacheDir = row.localCacheDir || row.lastBundleDir || row.lastBundleArchive || '';
  const message = inUse
    ? `确认删除该制品源的本地交付包？\n\n${cacheDir}\n\n本地缓存中有正在使用的交付包，删除后需要重新下载并选择交付包。`
    : `确认删除该制品源的本地交付包？\n\n${cacheDir}\n\n本地缓存的全部版本都会被删除，云端制品不受影响。`;
  try {
    await ElMessageBox.confirm(message, '清理本地缓存', {
      type: 'warning',
      confirmButtonText: '删除',
      cancelButtonText: '取消'
    });
  } catch {
    return;
  }

  removingId.value = row.id;
  try {
    const result = await deleteLocalBundle(row.id);
    await reloadProjectState();
    ElMessage.success(`已清理本地交付包，释放 ${artifactSizeText(result.freedBytes)}`);
    await Promise.all([loadSources(), loadLocalBundles()]);
    if (activeSource.value) {
      await loadCachedReleases();
      await loadReleases({ reset: true });
    }
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    removingId.value = '';
  }
}

function openRelease(row) {
  if (downloading.value) {
    ElMessage.info('已有交付包正在下载，请等待下载完成');
    return false;
  }
  releaseSource.value = activeSource.value;
  release.value = row;
  bundle.value = null;
  downloadError.value = '';
  progress.percent = 0;
  progress.stage = '';
  progress.phase = '';
  releaseVisible.value = true;
  return true;
}

async function download() {
  if (downloading.value || !release.value || !releaseSource.value) return;
  const selected = release.value;
  const source = releaseSource.value;
  downloading.value = true;
  progress.percent = 0;
  progress.stage = '准备下载';
  progress.phase = 'prepare';
  bundle.value = null;
  downloadError.value = '';
  try {
    const result = await downloadArtifact(source.id, selected, (event) => {
      progress.phase = event.stage;
      if (event.stage === 'download') {
        const total = Number(event.total || 0);
        const done = Number(event.downloaded || 0);
        progress.percent = total > 0 ? Math.min(99, Math.round((done / total) * 100)) : 0;
        progress.stage = `下载中 ${artifactSizeText(done)} / ${artifactSizeText(total)}`;
      } else if (event.stage === 'verify') {
        progress.percent = 99;
        progress.stage = '正在校验压缩包';
      } else if (event.stage === 'done') {
        progress.percent = 100;
        progress.stage = '完成';
      }
    });
    bundle.value = result;
    progress.percent = 100;
    progress.stage = '完成';
    ElMessage.success('原始交付包已下载');
    if (activeSourceId.value === source.id) {
      releases.value = releases.value.map((item) =>
        item.version === result.version ? { ...item, localArchive: result.archive, localDir: '' } : item
      );
    }
    await Promise.all([loadSources(), loadLocalBundles()]);
    if (activeSource.value) {
      await loadReleases({ reset: true });
    }
  } catch (error) {
    downloadError.value = errorText(error);
    ElMessage.error(errorText(error));
    progress.percent = 0;
    progress.stage = '';
    progress.phase = '';
  } finally {
    downloading.value = false;
  }
}

function openDeployment(row, source) {
  if (!source || !isDownloaded(row)) return;
  const versionLabel = versionText(row);
  emit('go-wizard', {
    sourceId: source.id,
    version: row.version,
    path: localPath(row),
    archive: !row.localDir && Boolean(row.localArchive),
    label: `${source.name}（${versionLabel}）`
  });
  ElMessage.success('已选择该版本，请在部署向导中确认目标后执行部署');
}

function deployLocalVersion(row) {
  openDeployment(row, activeSource.value);
}

function goSourceSettings() {
  emit('go-settings', 'artifacts');
}

function openRuntimeLogs() {
  emit('go-settings', 'logs');
}

function deployBundle() {
  if (!bundle.value) return;
  releaseVisible.value = false;
  openDeployment({ version: bundle.value.version, localArchive: bundle.value.archive }, releaseSource.value);
}

async function openRunUrl(item) {
  const url = item?.runUrl;
  if (!url) return;
  try {
    await openArtifactRunUrl(url);
  } catch (error) {
    ElMessage.error(errorText(error));
  }
}

onMounted(refreshOverview);
</script>

<style scoped>
.artifact-view {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.back-button {
  margin-bottom: 8px;
  padding: 0;
  color: var(--text-secondary);
}

.local-bundles-card {
  padding: 18px 20px;
}

.local-bundles-card .card-title-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  flex-wrap: wrap;
  margin-bottom: 12px;
}

.local-bundles-card .card-title-bar h3 {
  font-size: 14px;
  font-weight: 650;
  color: var(--text-main);
}

.local-bundles-card .hint {
  display: inline-block;
  margin-top: 2px;
  font-size: 12px;
  color: var(--text-muted);
}

.dir-meta {
  display: flex;
  align-items: center;
}

.local-alert {
  margin-bottom: 12px;
}

.local-table {
  width: 100%;
}
</style>
