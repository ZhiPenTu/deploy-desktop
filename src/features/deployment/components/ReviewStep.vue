<template>
  <div :class="embedded ? 'review-section' : 'step-card'" v-loading="checkingReview">
    <div class="section-heading">
      <div>
        <h3>核对目标环境</h3>
        <p class="desc">
          {{
            embedded
              ? '部署前核对目标环境。有阻断项时先处理，其余信息仅作确认。'
              : '检查目标机器是否已有部署、所需镜像和制品文件；缺什么就在这里补齐，再进入部署。'
          }}
        </p>
      </div>
      <el-button :loading="checkingReview" :disabled="busy" @click="emit('recheck')">
        重新检查
      </el-button>
    </div>
    <el-alert v-if="reviewError" :title="reviewError" type="error" :closable="false" show-icon />
    <el-alert
      v-if="imageResult && !embedded"
      :title="imageResult"
      type="success"
      :closable="false"
      show-icon
    />
    <el-collapse v-if="imageDiagnostics" class="image-diagnostics">
      <el-collapse-item title="查看镜像处理详情" name="images">
        <pre>{{ imageDiagnostics }}</pre>
      </el-collapse-item>
    </el-collapse>
    <template v-if="review">
      <div class="status-row">
        <span v-if="targetLabel">目标 {{ targetLabel }}</span>
        <el-tag :type="review.hasDeployment ? 'primary' : 'info'">
          {{ review.hasDeployment ? '检测到现有部署' : '未检测到现有部署' }}
        </el-tag>
        <span>制品版本 {{ version || '未标记' }}</span>
        <span>{{ review.services?.filter((service) => service.change !== 'removed').length }} 个服务</span>
        <span v-if="review.targetPlatform">目标架构 {{ review.targetPlatform }}</span>
        <span v-if="totalImageCount">镜像 {{ readyImageCount }} / {{ totalImageCount }} 已就绪</span>
        <span v-if="artifactProblemCount">制品 {{ artifactProblemCount }} 项待处理</span>
      </div>
      <div class="section-heading compose-review-heading">
        <p class="field-hint">部署清单：{{ review.composeFile }}</p>
        <el-button :disabled="busy" @click="openConfigDiff()">查看配置对比</el-button>
      </div>
      <el-alert
        v-if="review.hasDeployment && review.composeChanged"
        title="配置有变化。完整版本部署会替换全部部署配置，并在失败时恢复上一版本。"
        type="info"
        :closable="false"
        show-icon
      />
      <el-alert
        v-if="review.projectChanged"
        :title="`本次部署会切换 Compose 项目：${review.currentProjectName} -> ${review.projectName}`"
        type="warning"
        :closable="false"
        show-icon
      >
        <p>
          新版本使用自己的数据卷；新项目数据卷不存在时会从空白数据库开始。旧项目数据卷会保留，但不会自动迁移。需要旧数据时请先备份或迁移。
        </p>
      </el-alert>
      <el-alert
        v-for="warning in review.warnings || []"
        :key="warning"
        :title="safeText(warning)"
        type="info"
        :closable="false"
        show-icon
        class="review-warning"
      />
      <el-tabs :model-value="reviewTab" @update:model-value="(value) => emit('update:review-tab', value)">
        <el-tab-pane label="服务清单比对" name="services">
          <el-table :data="review.services || []" size="small" empty-text="未读取到服务清单">
            <el-table-column prop="name" label="服务" min-width="140" />
            <el-table-column label="制品镜像" min-width="240">
              <template #default="{ row }">
                <code>{{ row.image || '未声明' }}</code>
              </template>
            </el-table-column>
            <el-table-column label="当前镜像" min-width="220">
              <template #default="{ row }">
                <code>{{ row.currentImage || '未部署' }}</code>
              </template>
            </el-table-column>
            <el-table-column label="变化" width="110">
              <template #default="{ row }">
                <el-button
                  v-if="row.change !== 'unchanged'"
                  link
                  type="warning"
                  :aria-label="`查看 ${row.name} 的配置差异`"
                  @click="openConfigDiff(row.name)"
                >
                  {{ changeLabel(row.change) }}
                </el-button>
                <el-tag v-else size="small" type="info">
                  {{ changeLabel(row.change) }}
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column label="容器状态" width="110">
              <template #default="{ row }">{{ stateLabel(row.containerState) }}</template>
            </el-table-column>
          </el-table>
        </el-tab-pane>
        <el-tab-pane label="制品文件" name="artifacts">
          <p class="field-hint tab-hint">{{ artifactHint }}</p>
          <el-alert
            v-for="issue in review.artifactIssues || []"
            :key="issue"
            :title="issue"
            type="warning"
            :closable="false"
            show-icon
            class="artifact-alert"
          />
          <el-table :data="review.artifacts || []" size="small" empty-text="交付包未声明制品文件">
            <el-table-column label="制品" min-width="150">
              <template #default="{ row }">
                {{ row.label || row.key }}
                <span class="muted">（{{ row.kind === 'dir' ? '目录' : '文件' }}）</span>
              </template>
            </el-table-column>
            <el-table-column label="目标位置" min-width="280">
              <template #default="{ row }">
                <code>{{ row.target }}</code>
              </template>
            </el-table-column>
            <el-table-column label="状态" width="100">
              <template #default="{ row }">
                <el-tag size="small" :type="artifactStatusTone(row.status, review.hasDeployment)">
                  {{ artifactStatusLabel(row.status, review.hasDeployment) }}
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column label="大小或文件数" width="170">
              <template #default="{ row }">
                <template v-if="row.kind === 'dir'">
                  {{ row.actualFiles || 0 }} / {{ row.expectedFiles || 0 }} 个文件
                </template>
                <template v-else>
                  {{ formatSize(row.actualBytes) }} / {{ formatSize(row.expectedBytes) }}
                </template>
              </template>
            </el-table-column>
          </el-table>
          <div v-if="artifactFixableCount" class="input-row wrap artifact-actions">
            <el-button
              v-if="artifactFixableCount"
              type="primary"
              :disabled="busy || !review.ready"
              @click="emit('next')"
            >
              下一步：部署完整版本
            </el-button>
            <p class="field-hint">
              下一步会写入交付包声明的全部受管文件；缺失、不一致或无法核对的路径会随部署一并替换。
            </p>
          </div>
        </el-tab-pane>
        <el-tab-pane label="镜像与修复" name="images">
          <div class="image-summary">
            <span>待处理 {{ imagePendingCount }} 个</span>
            <span v-if="imageCounts.missing">缺失 {{ imageCounts.missing }} 个</span>
            <span v-if="imageCounts.mismatch">架构不匹配 {{ imageCounts.mismatch }} 个</span>
            <span v-if="imageCounts.failed">检查失败 {{ imageCounts.failed }} 个</span>
            <span v-if="imageCounts.invalid">地址无效 {{ imageCounts.invalid }} 个</span>
          </div>
          <el-alert
            v-if="!review.dockerRunning"
            title="目标 Docker 未运行，当前无法检查或拉取镜像。请返回环境检测启动 Docker 后重新检查。"
            type="warning"
            :closable="false"
            show-icon
          />
          <el-table :data="review.images || []" size="small" empty-text="清单中没有镜像">
            <el-table-column label="所需镜像" min-width="260">
              <template #default="{ row }">
                <code>{{ row.imageRef }}</code>
              </template>
            </el-table-column>
            <el-table-column label="服务" min-width="130">
              <template #default="{ row }">{{ row.services?.join('、') }}</template>
            </el-table-column>
            <el-table-column label="状态" width="115">
              <template #default="{ row }">
                <el-tag size="small" :type="imageStatusTone(row.status)">
                  {{ imageStatusLabel(row.status) }}
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column label="原因与处理" min-width="280">
              <template #default="{ row }">{{ imageStatusDetail(row) }}</template>
            </el-table-column>
          </el-table>
          <el-alert
            v-if="imagePendingCount"
            :title="`仍有 ${imagePendingCount} 个镜像未就绪，请从本机镜像或离线包上传并导入，或在下方手动拉取。`"
            type="warning"
            :closable="false"
            show-icon
          />
          <div
            v-if="localImageCandidates.length || loadingLocalImages || localImagesError"
            class="image-preparation local-preparation"
          >
            <div class="preparation-head">
              <div>
                <h4>从本机镜像准备</h4>
                <p class="field-hint">
                  勾选本机已有镜像，先导出为离线包，再上传到{{ isRemote ? '目标主机' : '本机' }}导入。
                  仅列出与待处理镜像标签一致的本机镜像。
                </p>
              </div>
              <el-button
                link
                type="primary"
                :loading="loadingLocalImages"
                :disabled="busy"
                @click="emit('refresh-local-images')"
              >
                刷新列表
              </el-button>
            </div>
            <el-alert
              v-if="localImagesError"
              :title="localImagesError"
              type="warning"
              :closable="false"
              show-icon
              class="offline-alert"
            />
            <el-table
              v-if="localImageCandidates.length"
              ref="localImageTableRef"
              :data="localImageCandidates"
              size="small"
              row-key="reference"
              max-height="240"
              @selection-change="handleLocalSelection"
            >
              <el-table-column
                type="selection"
                width="44"
                :selectable="localImageSelectable"
              />
              <el-table-column label="镜像" min-width="240">
                <template #default="{ row }">
                  <code>{{ row.reference }}</code>
                </template>
              </el-table-column>
              <el-table-column label="架构" width="120">
                <template #default="{ row }">{{ row.architecture || '未知' }}</template>
              </el-table-column>
              <el-table-column label="大小" width="110">
                <template #default="{ row }">
                  {{ row.sizeText || formatSize(row.sizeBytes) }}
                </template>
              </el-table-column>
              <el-table-column label="状态" width="110">
                <template #default="{ row }">
                  <el-tag
                    size="small"
                    :type="localImageArchitectureMatches(row) ? 'success' : 'warning'"
                    effect="plain"
                  >
                    {{ localImageArchitectureMatches(row) ? '可用' : '架构不匹配' }}
                  </el-tag>
                </template>
              </el-table-column>
            </el-table>
            <p v-else-if="!loadingLocalImages" class="field-hint">
              本机没有与待处理镜像匹配的镜像。
            </p>
            <div v-if="localImageCandidates.length" class="input-row wrap offline-actions">
              <el-button
                type="primary"
                :loading="importingImages"
                :disabled="busy || !selectedLocalCount"
                @click="emitLocalImport"
              >
                上传并导入
              </el-button>
              <span v-if="selectedLocalCount" class="field-hint">
                已选择 {{ selectedLocalCount }} 个本机镜像
              </span>
            </div>
          </div>
          <div v-if="imagePendingCount" class="image-preparation">
            <div class="preparation-head">
              <div>
                <h4>从离线镜像包准备</h4>
                <p class="field-hint">
                  {{ imageSummary }} 勾选本机离线包后上传并导入{{ isRemote ? '目标主机' : '本机' }} Docker。
                </p>
              </div>
              <el-button
                link
                type="primary"
                :loading="loadingOfflinePackages"
                :disabled="busy"
                @click="emit('refresh-offline-packages')"
              >
                刷新列表
              </el-button>
            </div>
            <p class="field-hint">离线包目录：{{ offlineDir || '设置中的离线包目录' }}</p>
            <el-alert
              v-if="offlineError"
              :title="offlineError"
              type="warning"
              :closable="false"
              show-icon
              class="offline-alert"
            />
            <el-table
              v-if="offlinePackages.length"
              ref="offlineTableRef"
              :data="offlinePackages"
              size="small"
              row-key="name"
              max-height="280"
              @selection-change="handleOfflineSelection"
            >
              <el-table-column type="selection" width="44" />
              <el-table-column prop="name" label="离线包文件" min-width="220" />
              <el-table-column label="对应镜像" min-width="260">
                <template #default="{ row }">
                  <code v-if="row.imageRefs?.length">{{ row.imageRefs.join('、') }}</code>
                  <span v-else class="muted">未记录对应镜像</span>
                </template>
              </el-table-column>
              <el-table-column label="大小" width="110">
                <template #default="{ row }">{{ formatSize(row.sizeBytes) }}</template>
              </el-table-column>
            </el-table>
            <p v-else-if="!loadingOfflinePackages" class="field-hint">
              离线包目录中没有文件，请先在「镜像与离线包」中导出镜像包。
            </p>
            <div class="input-row wrap offline-actions">
              <el-button
                type="primary"
                :loading="importingImages"
                :disabled="busy || !selectedOfflineCount"
                @click="emitOfflineImport"
              >
                上传并导入
              </el-button>
              <span v-if="selectedOfflineCount" class="field-hint">
                已选择 {{ selectedOfflineCount }} 个离线包
              </span>
              <el-button :disabled="busy" @click="emit('recheck')">重新检查</el-button>
            </div>
            <div v-if="manualPullCommands.length" class="manual-pull">
              <div class="manual-pull-head">
                <h4>手动拉取</h4>
                <div class="manual-pull-actions">
                  <el-button
                    size="small"
                    :loading="openingTerminal"
                    :disabled="busy"
                    @click="openTerminal"
                  >
                    打开终端
                  </el-button>
                  <el-button size="small" :disabled="busy" @click="copyManualPullCommands">
                    复制指令
                  </el-button>
                </div>
              </div>
              <p class="field-hint">
                离线包无法使用时，可复制以下指令到{{ targetLabel }}终端执行，完成后点击「重新检查」。
                所有指令都会带上目标平台。也可以在本机执行后，通过上方「从本机镜像准备」上传并导入。
              </p>
              <p v-if="hasDigestPull" class="field-hint">
                带 @sha256 的镜像会按标签拉取目标平台版本；如果拉取后核对仍显示缺失，说明标签内容与交付包固定摘要不一致，需要重新生成制品。
              </p>
              <pre>{{ manualPullCommands.join('\n') }}</pre>
            </div>
          </div>
          <div v-else class="image-preparation image-ready">
            <h4>镜像已就绪</h4>
            <p class="field-hint">目标 Docker 已具备清单中的全部镜像，可以直接继续。</p>
            <el-button :disabled="busy" @click="emit('recheck')">重新检查</el-button>
          </div>
        </el-tab-pane>
        <el-tab-pane label="端口检查" name="ports">
          <p class="field-hint tab-hint">
            端口按交付包 Compose 清单的 ports 检查；当前部署自身占用的端口会在部署时释放。
          </p>
          <el-table :data="review.ports || []" size="small" empty-text="交付包没有发布固定宿主机端口">
            <el-table-column prop="port" label="端口" width="90" />
            <el-table-column label="协议" width="80">
              <template #default="{ row }">{{ String(row.protocol || 'tcp').toUpperCase() }}</template>
            </el-table-column>
            <el-table-column prop="service" label="服务" min-width="150" />
            <el-table-column label="状态" width="120">
              <template #default="{ row }">
                <el-tag size="small" :type="portStatusTone(row.status)">
                  {{ portStatusLabel(row.status) }}
                </el-tag>
              </template>
            </el-table-column>
            <el-table-column label="占用者" min-width="170">
              <template #default="{ row }">
                <span v-if="row.occupant">{{ row.occupant }}</span>
                <span v-else class="muted">无</span>
              </template>
            </el-table-column>
          </el-table>
          <el-alert
            v-if="portConflictCount"
            :title="`${portConflictCount} 个端口被其他容器或进程占用，部署前请确认。`"
            type="warning"
            :closable="false"
            show-icon
          />
        </el-tab-pane>
      </el-tabs>
      <ConfigDiffDialog
        v-if="configDiffOpen"
        v-model="configDiffOpen"
        :review="review"
        :service-name="configDiffService"
        :version="version"
      />
      <div v-if="containerConflicts.length" class="conflict-box">
        <div class="conflict-header">
          <strong>检测到同名容器冲突（{{ containerConflicts.length }} 个）</strong>
          <p class="field-hint">
            以下容器已存在于目标主机，但不属于当前所选部署目录。可切换到原有部署目录进行平滑更新，或清理冲突容器后部署到当前目录。
          </p>
        </div>
        <ul class="conflict-list">
          <li v-for="item in containerConflicts" :key="item.containerName">
            <code>{{ item.containerName }}</code>
            <span class="muted">（{{ stateLabel(item.state) }}）</span>
            <span v-if="item.installDir"> · 归属目录：<code>{{ item.installDir }}</code></span>
          </li>
        </ul>
        <div class="conflict-actions">
          <el-button
            v-if="suggestedInstallDir"
            type="primary"
            size="small"
            :disabled="busy || cleaningConflicts"
            @click="emit('switch-install-dir', suggestedInstallDir)"
          >
            切换到 {{ suggestedInstallDir }} 并重新检查
          </el-button>
          <el-button
            type="danger"
            plain
            size="small"
            :loading="cleaningConflicts"
            :disabled="busy"
            @click="handleCleanupConflicts"
          >
            清理冲突容器并重新检查
          </el-button>
        </div>
        <div class="conflict-volume-option">
          <el-checkbox v-model="cleanupRemoveVolumes" :disabled="busy || cleaningConflicts">
            清理冲突容器时同时删除旧项目数据卷（将清空数据库等持久化数据，请谨慎勾选）
          </el-checkbox>
        </div>
      </div>
      <ul v-if="review.issues?.length" class="issue-list">
        <li v-for="issue in review.issues" :key="issue">
          {{ safeText(issue) }}
        </li>
      </ul>
    </template>
    <div v-if="!embedded" class="step-footer">
      <el-button :disabled="busy" @click="emit('previous')">上一步</el-button>
      <div class="footer-actions">
        <p v-if="imageNextBlockedReason" class="next-blocked" role="status">
          {{ imageNextBlockedReason }}
        </p>
        <el-button type="primary" :disabled="busy || !review?.ready" @click="emit('next')">
          下一步：部署版本
          <el-icon class="el-icon--right"><ArrowRight /></el-icon>
        </el-button>
      </div>
    </div>

    <TaskProgressDialog
      v-model:visible="imageDialogVisible"
      :title="importingImages ? '正在准备镜像' : '镜像处理结果'"
      :running="importingImages"
      :percent="imageProgress?.percent ?? (importingImages || reviewError ? 0 : 100)"
      :status="importingImages ? '' : reviewError ? 'exception' : 'success'"
      :stage-text="imageDialogStage"
      :summary="importingImages ? '' : imageResult || reviewError"
      :summary-type="reviewError ? 'error' : 'success'"
      :result-log="imageDiagnostics"
      log-title="镜像处理详情"
    />
  </div>
</template>

<script setup>
import { computed, ref, watch } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import { ArrowRight } from '@element-plus/icons-vue';
import TaskProgressDialog from '../../../shared/components/TaskProgressDialog.vue';
import ConfigDiffDialog from './ConfigDiffDialog.vue';
import { cleanupConflictContainers, openSshTerminal } from '../../../api/tauri.js';
import {
  artifactStatusLabel,
  artifactStatusTone,
  changeLabel,
  stateLabel
} from '../domain/review.js';
import {
  imageStatusDetail,
  imageStatusLabel,
  imageStatusTone,
  pullableImages
} from '../domain/images.js';
import { formatSize } from '../../../shared/format.js';
import { safeText } from '../domain/errors.js';

const props = defineProps({
  embedded: { type: Boolean, default: false },
  targetLabel: { type: String, default: '' },
  checkingReview: { type: Boolean, default: false },
  busy: { type: Boolean, default: false },
  reviewError: { type: String, default: '' },
  review: { type: Object, default: null },
  version: { type: String, default: '' },
  isRemote: { type: Boolean, default: false },
  terminalTarget: { type: Object, default: () => ({}) },
  offlinePackages: { type: Array, default: () => [] },
  offlineDir: { type: String, default: '' },
  offlineError: { type: String, default: '' },
  loadingOfflinePackages: { type: Boolean, default: false },
  localImages: { type: Array, default: () => [] },
  localImagesError: { type: String, default: '' },
  loadingLocalImages: { type: Boolean, default: false },
  imageCounts: { type: Object, default: () => ({}) },
  imagePendingCount: { type: Number, default: 0 },
  imageNextBlockedReason: { type: String, default: '' },
  imagePhase: { type: String, default: '' },
  imageProgress: { type: Object, default: null },
  imageDiagnostics: { type: String, default: '' },
  imageResult: { type: String, default: '' },
  importingImages: { type: Boolean, default: false },
  reviewTab: { type: String, default: 'images' }
});

const emit = defineEmits([
  'recheck',
  'update:review-tab',
  'refresh-offline-packages',
  'import-offline-packages',
  'refresh-local-images',
  'import-local-images',
  'previous',
  'next',
  'switch-install-dir'
]);

const cleaningConflicts = ref(false);
const cleanupRemoveVolumes = ref(false);
const containerConflicts = computed(() => props.review?.containerConflicts || []);
const suggestedInstallDir = computed(() => {
  const dirs = Array.from(
    new Set(
      containerConflicts.value
        .map((item) => String(item.installDir || '').trim())
        .filter(Boolean)
    )
  );
  return dirs.length === 1 ? dirs[0] : '';
});

async function handleCleanupConflicts() {
  if (cleaningConflicts.value || !containerConflicts.value.length) return;
  const names = containerConflicts.value.map((item) => item.containerName);
  const composeProjects = Array.from(
    new Set(
      containerConflicts.value
        .map((item) => String(item.composeProject || '').trim())
        .filter(Boolean)
    )
  );
  const volumeNote = cleanupRemoveVolumes.value
    ? '同时将删除旧项目关联的数据卷（数据库等持久化数据会被清空且不可恢复）。'
    : '原有数据卷将被保留，不会删除数据库等持久化数据。';
  try {
    await ElMessageBox.confirm(
      `确认停止并移除以下 ${names.length} 个冲突容器？\n\n${names.join('、')}\n\n${volumeNote}`,
      '确认清理冲突容器',
      {
        type: 'warning',
        confirmButtonText: cleanupRemoveVolumes.value ? '确认移除容器与数据卷' : '确认移除容器',
        cancelButtonText: '取消'
      }
    );
  } catch {
    return;
  }
  cleaningConflicts.value = true;
  try {
    const res = await cleanupConflictContainers(
      names,
      composeProjects,
      cleanupRemoveVolumes.value,
      props.isRemote ? props.terminalTarget : null
    );
    cleanupRemoveVolumes.value = false;
    ElMessage.success(res?.message || '冲突容器已清理');
    emit('recheck');
  } catch (error) {
    ElMessage.error(safeText(error) || '清理冲突容器失败');
  } finally {
    cleaningConflicts.value = false;
  }
}

const configDiffOpen = ref(false);
const configDiffService = ref('');
const imageDialogVisible = ref(false);
const imageDialogStage = computed(() => {
  if (props.imageProgress?.message) {
    return props.imagePhase
      ? `${props.imagePhase} · ${props.imageProgress.message}`
      : props.imageProgress.message;
  }
  return props.imagePhase || '';
});
watch(
  () => props.importingImages,
  (running) => {
    if (running) imageDialogVisible.value = true;
  }
);

const offlineTableRef = ref(null);
const selectedOfflineFiles = ref([]);
const totalImageCount = computed(() => props.review?.images?.length || 0);
const readyImageCount = computed(
  () => props.review?.images?.filter((image) => image.status === 'ready').length || 0
);
const imageSummary = computed(() => {
  const counts = props.imageCounts || {};
  const parts = [];
  if (counts.missing) parts.push(`缺失 ${counts.missing} 个`);
  if (counts.mismatch) parts.push(`架构不匹配 ${counts.mismatch} 个`);
  if (counts.failed) parts.push(`检查失败 ${counts.failed} 个`);
  if (counts.invalid) parts.push(`地址无效 ${counts.invalid} 个`);
  return parts.length ? `${parts.join('，')}。` : '所需镜像均已具备。';
});
const portConflictCount = computed(
  () =>
    (props.review?.ports || []).filter((port) =>
      ['docker', 'busy', 'unknown'].includes(port.status)
    ).length
);
const portStatusLabel = (status) =>
  ({
    free: '空闲',
    owned: '当前部署',
    docker: '其他容器',
    busy: '被进程占用',
    unknown: '无法确认'
  })[status] || '无法确认';
const portStatusTone = (status) =>
  ({
    free: 'success',
    owned: 'info',
    docker: 'warning',
    busy: 'warning',
    unknown: 'info'
  })[status] || 'info';
const selectedOfflineCount = computed(() => selectedOfflineFiles.value.length);
const localImageTableRef = ref(null);
const selectedLocalReferences = ref([]);
const imageKey = (reference) => String(reference || '').split('@')[0].trim();
const targetPlatform = computed(() => props.review?.targetPlatform || '');
const localImageArchitectureMatches = (image) =>
  !targetPlatform.value || !image.architecture || image.architecture === targetPlatform.value;
const localImageCandidates = computed(() => {
  const pending = new Set(
    (props.review?.images || [])
      .filter((image) => image.status !== 'ready')
      .map((image) => imageKey(image.imageRef))
  );
  return (props.localImages || [])
    .filter((image) => image.exportable && pending.has(imageKey(image.reference)))
    .sort(
      (left, right) =>
        Number(localImageArchitectureMatches(right)) -
        Number(localImageArchitectureMatches(left))
    );
});
const selectedLocalCount = computed(() => selectedLocalReferences.value.length);
const artifactProblemCount = computed(() => {
  if (!props.review?.hasDeployment) return 0;
  return (props.review.artifacts || []).filter((artifact) => artifact.status !== 'present').length;
});
const artifactFixableCount = computed(
  () =>
    (props.review?.artifacts || []).filter((artifact) =>
      ['missing', 'incomplete', 'unconfirmed', 'invalid'].includes(artifact.status)
    ).length
);
const artifactHint = computed(() => {
  if (!props.review?.artifacts?.length) {
    return '交付包没有声明需要写入目标目录的制品文件。';
  }
  return props.review.hasDeployment
    ? '这里显示目标机上实际存在的制品文件；下一步会部署完整版本，全部受管文件以交付包为准。'
    : '首次部署会在下一步把这些制品文件写入目标目录。';
});
const manualPullImages = computed(() => pullableImages(props.review?.images || []));
const manualPullCommands = computed(() =>
  manualPullImages.value.map((image) => {
    const platform = image.targetPlatform || props.review?.targetPlatform;
    const reference = String(image.imageRef || '').split('@')[0].trim() || image.imageRef;
    return platform
      ? `docker pull --platform ${platform} ${reference}`
      : `docker pull ${reference}`;
  })
);
const hasDigestPull = computed(() =>
  manualPullImages.value.some((image) => String(image.imageRef || '').includes('@sha256:'))
);

function handleOfflineSelection(rows) {
  selectedOfflineFiles.value = (rows || []).map((row) => row.name).filter(Boolean);
}

function emitOfflineImport() {
  if (!selectedOfflineFiles.value.length) return;
  emit('import-offline-packages', [...selectedOfflineFiles.value]);
}

function localImageSelectable(image) {
  return image.exportable && localImageArchitectureMatches(image);
}

function handleLocalSelection(rows) {
  selectedLocalReferences.value = (rows || []).map((row) => row.reference).filter(Boolean);
}

function emitLocalImport() {
  if (!selectedLocalReferences.value.length) return;
  emit('import-local-images', [...selectedLocalReferences.value]);
}

watch(
  () => props.imageResult,
  (value) => {
    if (!value) return;
    selectedOfflineFiles.value = [];
    selectedLocalReferences.value = [];
    offlineTableRef.value?.clearSelection?.();
    localImageTableRef.value?.clearSelection?.();
  }
);

const openingTerminal = ref(false);

async function openTerminal() {
  if (openingTerminal.value) return;
  openingTerminal.value = true;
  try {
    const target = props.terminalTarget || {};
    await openSshTerminal(
      target.host || '',
      Number(target.port) || 22,
      target.user || '',
      target.keyPath || null
    );
  } catch (error) {
    ElMessage.error(safeText(error?.message || error) || '打开终端失败，请手动打开终端');
  } finally {
    openingTerminal.value = false;
  }
}

async function copyManualPullCommands() {
  try {
    await navigator.clipboard.writeText(manualPullCommands.value.join('\n'));
    ElMessage.success('拉取指令已复制');
  } catch {
    ElMessage.error('复制失败，请手动选择指令');
  }
}

function openConfigDiff(serviceName = '') {
  configDiffService.value = serviceName;
  configDiffOpen.value = true;
}

watch(
  () => props.review,
  () => {
    configDiffOpen.value = false;
    configDiffService.value = '';
  }
);
</script>

<style scoped>
.step-card {
  padding: 26px 28px;
  background: var(--panel-bg);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-card);
}
h3 {
  font-size: 16px;
  font-weight: 650;
  letter-spacing: -0.01em;
  margin-bottom: 6px;
  color: var(--text-main);
}
h4 {
  font-size: 14px;
  font-weight: 600;
  margin-bottom: 8px;
  color: var(--text-main);
}
.desc {
  color: var(--text-muted);
  font-size: 12.5px;
  line-height: 1.6;
  margin-bottom: 22px;
}
.section-heading {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}
.compose-review-heading {
  align-items: center;
  margin-bottom: 12px;
}
.compose-review-heading .field-hint {
  flex: 1;
  margin-top: 0;
}
.status-row {
  display: flex;
  align-items: center;
  gap: 12px;
  flex-wrap: wrap;
  margin: 16px 0;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.issue-list {
  padding: 14px 18px 14px 34px;
  margin: 16px 0;
  color: var(--warning-color);
  background: var(--warning-soft);
  border: 1px solid rgba(245, 158, 11, 0.2);
  border-radius: var(--radius-sm);
  font-size: 12px;
  line-height: 1.8;
}
.input-row {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
}
.input-row .el-input {
  flex: 1;
  min-width: 150px;
}
.wrap {
  flex-wrap: wrap;
}
.field-hint {
  width: 100%;
  font-size: 12px;
  color: var(--text-muted);
  line-height: 1.65;
  margin-top: 6px;
  overflow-wrap: anywhere;
}
.tab-hint {
  margin: 0 0 12px;
}
.artifact-alert {
  margin-bottom: 12px;
}
.review-warning {
  margin-bottom: 12px;
}
.digest-alert {
  margin-top: 12px;
}
.artifact-actions {
  margin-top: 14px;
}
.image-summary {
  display: flex;
  gap: 14px;
  flex-wrap: wrap;
  margin-bottom: 12px;
  color: var(--text-secondary);
  font-size: 12.5px;
}
.preparation-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}
.preparation-head .field-hint {
  margin: 0;
}
.offline-alert {
  margin: 12px 0;
}
.image-preparation {
  padding: 18px 20px;
  background: var(--panel-subtle);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  margin-top: 20px;
}
.image-preparation .input-row {
  margin-top: 14px;
}
.image-preparation .el-radio-group {
  margin-top: 14px;
}
.image-ready {
  display: flex;
  align-items: center;
  gap: 16px;
  flex-wrap: wrap;
}
.image-ready .field-hint {
  flex: 1;
  min-width: 220px;
  margin: 0;
}
.registry-groups {
  display: grid;
  gap: 12px;
  margin-top: 14px;
}
.registry-group {
  padding: 14px 16px;
  background: var(--panel-bg);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
}
.registry-group-title {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 8px;
  font-size: 13px;
  font-weight: 600;
}
.registry-group-title .field-hint {
  width: auto;
  margin: 0;
  font-weight: 400;
}
.registry-group .el-select,
.registry-group .el-input {
  width: 100%;
}
.registry-group .el-input {
  margin-top: 10px;
}
.offline-row {
  margin-top: 14px;
}
.image-progress {
  margin-top: 16px;
  font-size: 13px;
}
.image-diagnostics pre {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
.manual-pull {
  margin-top: 18px;
  padding-top: 16px;
  border-top: 1px dashed var(--border-color);
}
.manual-pull-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}
.manual-pull-actions {
  display: flex;
  align-items: center;
  gap: 8px;
}
.manual-pull pre {
  margin: 10px 0 0;
  padding: 12px;
  background: var(--panel-bg);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  white-space: pre-wrap;
  overflow-wrap: anywhere;
  font-size: 12px;
}
code {
  font-size: 12px;
  overflow-wrap: anywhere;
}
:deep(.el-table .cell) {
  overflow-wrap: anywhere;
}
.muted {
  color: var(--text-muted);
  font-size: 12px;
}
.step-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  padding-top: 22px;
  margin-top: 26px;
  border-top: 1px solid var(--border-color);
}
.footer-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 14px;
  flex-wrap: wrap;
}
.next-blocked {
  margin: 0;
  color: var(--text-muted);
  font-size: 12px;
  line-height: 1.5;
}
.conflict-box {
  margin-top: 14px;
  padding: 14px 16px;
  border: 1px solid var(--el-color-warning-light-5);
  border-radius: var(--radius-sm);
  background: var(--el-color-warning-light-9);
}
.conflict-header strong {
  display: block;
  margin-bottom: 4px;
  font-size: 13px;
}
.conflict-list {
  margin: 10px 0;
  padding-left: 18px;
  font-size: 12px;
  line-height: 1.8;
}
.conflict-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  margin-top: 10px;
}
.conflict-volume-option {
  margin-top: 8px;
}
@media (max-width: 760px) {
  .step-card {
    padding: 20px;
  }
  .step-footer,
  .section-heading {
    flex-wrap: wrap;
  }
  .footer-actions {
    justify-content: flex-start;
  }
}
</style>
