<template>
  <div class="page-view wizard-container">
    <div class="page-header">
      <div>
        <h2 class="page-title">部署向导</h2>
      <p class="page-subtitle">选择项目与制品，核对目标环境的服务、镜像与制品文件后部署完整版本</p>
      </div>
    </div>
    <DeploymentStepper :steps="steps" :active-step="activeStep" />

    <DeployTargetStep
      v-if="activeStep === 0"
      :has-project="hasProject"
      :projects="projects"
      :selected-project-id="selectedProjectId"
      :switching-project="switchingProject"
      :busy="busy"
      :target-label="targetLabel"
      :install-dir="config.installDir"
      :deploy-dir="config.deployDir"
      :is-remote="isRemote"
      :inventory-error="connectionInventory.error"
      :testing-ssh="testingSsh"
      :setting-key="settingKey"
      :ssh-message="sshMessage"
      :ssh-ok="sshOk"
      :host-ready="hostReady"
      @go-projects="emit('go-projects')"
      @select-project="selectProject"
      @test-connection="testConnection"
      @setup-access="setupAccess"
      @next="nextStep"
    />

    <EnvironmentStep
      v-if="activeStep === 1"
      :target-label="targetLabel"
      :is-remote="isRemote"
      :checking-env="checkingEnv"
      :fixing-docker-permission="fixingDockerPermission"
      :busy="busy"
      :env-error="envError"
      :env-data="envData"
      :auto-installing="autoInstalling"
      :auto-install-message="autoInstallMessage"
      :auto-install-percent="autoInstallPercent"
      :auto-install-steps="autoInstallSteps"
      :bundle-options="bundleOptions"
      :bundle-selection="bundleSelection"
      :bundle-options-loading="bundleOptionsLoading"
      :bundle-options-error="bundleOptionsError"
      :environment-ready="environmentReady"
      @recheck="checkEnvironment"
      @fix-docker-permission="fixDockerPermission"
      @auto-install="autoInstallDocker"
      @update:bundle-arch="selectBundleArch"
      @go-packages="emit('go-packages')"
      @previous="previousStep"
      @next="nextStep"
    />

    <div v-show="activeStep === 2 || activeStep === 3" class="step-card">
      <h3>{{ activeStep === 2 ? '选择部署制品' : '解压并校验制品' }}</h3>
      <p class="desc">
        {{
          activeStep === 2
            ? '选择需要部署的版本，支持在线制品源和本地交付包。'
            : '通过检查后，再读取服务清单并核对目标主机。'
        }}
      </p>
      <WizardArtifactPicker
        ref="artifactPicker"
        :connection="config"
        :stage="activeStep === 2 ? 'select' : 'prepare'"
        :disabled="executing"
        :preset="presetBundle"
        @chosen="artifactChosen"
        @selected="artifactPrepared"
        @busy-change="artifactBusy = $event"
        @go-artifacts="emit('go-artifacts')"
      />
      <div class="step-footer">
        <el-button :disabled="busy" @click="previousStep"> 上一步 </el-button>
        <el-button
          type="primary"
          :disabled="busy || (activeStep === 2 ? !candidate : !preparedBundle)"
          @click="nextStep"
        >
          {{ activeStep === 2 ? '下一步：解压制品' : '下一步：核对并部署' }}
          <el-icon class="el-icon--right"><ArrowRight /></el-icon>
        </el-button>
      </div>
    </div>

    <div v-if="activeStep === 4" class="deploy-step">
      <div class="step-card deploy-card">
        <div class="review-summary deploy-summary">
          <div class="review-summary-main">
            <strong>{{ reviewSummaryTitle }}</strong>
            <span class="field-hint">{{ reviewSummaryDetail }}</span>
            <span v-if="imageResult" class="review-result">{{ imageResult }}</span>
          </div>
          <el-tag v-if="review?.ready" type="success">可以部署</el-tag>
          <el-tag v-else-if="review" type="warning">需要处理</el-tag>
          <el-button v-if="!reviewBlocked" link @click="reviewExpanded = !reviewExpanded">
            {{ reviewExpanded ? '收起详情' : '展开详情' }}
          </el-button>
        </div>
        <ReviewStep
          v-if="reviewVisible"
          embedded
          :target-label="targetLabel"
          :checking-review="checkingReview"
          :busy="busy"
          :review-error="reviewError"
          :review="review"
          :version="preparedBundle?.version || ''"
          :is-remote="isRemote"
          :terminal-target="terminalTarget"
          :offline-packages="offlinePackages"
          :offline-dir="offlineDir"
          :offline-error="offlineError"
          :loading-offline-packages="loadingOfflinePackages"
          :local-images="localImages"
          :local-images-error="localImagesError"
          :loading-local-images="loadingLocalImages"
          :image-counts="imageCounts"
          :image-pending-count="imagePending.length"
          :image-next-blocked-reason="imageNextBlockedReason"
          :image-phase="imagePhase"
          :image-progress="imageProgress"
          :image-diagnostics="imageDiagnostics"
          :image-result="imageResult"
          :importing-images="importingImages"
          :review-tab="reviewTab"
          @recheck="loadReview"
          @switch-install-dir="switchInstallDir"
          @refresh-offline-packages="loadOfflinePackages"
          @import-offline-packages="importOfflinePackages"
          @refresh-local-images="loadLocalImages"
          @import-local-images="importLocalImages"
          @update:review-tab="reviewTab = $event"
          @next="reviewExpanded = false"
        />
        <div v-if="reviewVisible" class="deploy-divider"></div>
        <ExecuteStep
          embedded
          :target-label="targetLabel"
          :install-dir="config.installDir"
          :version="preparedBundle?.version || ''"
          :plan="bundlePlan"
          :review="review"
          :transaction="transaction"
          :busy="busy"
          :can-execute="canExecute"
          :artifact-selection-issue="artifactSelectionIssue"
          :preflighting="preflighting"
          :preflight-passed="preflightPassed"
          :preflight-message="preflightMessage"
          v-model:backup-database="backupDatabase"
          :project-change="projectChange"
          :executing="executing"
          :recovering-transaction="recoveringTransaction"
          :phase="phase"
          :operation-error="operationError"
          :progress-percent="progressPercent"
          :progress-step="progressStep"
          :progress-message="progressMessage"
          :elapsed-text="elapsedText"
          :result="result"
          :diagnostics="diagnostics"
          @previous="previousStep"
          @preflight="runPreflight"
          @execute="executeDeployment"
          @recover="restorePreviousVersion"
          @go-dashboard="emit('go-dashboard')"
        />
      </div>
    </div>
  </div>
</template>

<script setup>
import { computed, ref, watch } from 'vue';
import { ElMessage } from 'element-plus';
import { ArrowRight } from '@element-plus/icons-vue';
import DeploymentStepper from '../components/DeploymentStepper.vue';
import DeployTargetStep from '../components/DeployTargetStep.vue';
import EnvironmentStep from '../components/EnvironmentStep.vue';
import ExecuteStep from '../components/ExecuteStep.vue';
import ReviewStep from '../components/ReviewStep.vue';
import WizardArtifactPicker from '../../artifacts/components/WizardArtifactPicker.vue';
import { useDeploymentWizard } from '../composables/useDeploymentWizard.js';
import { connectionInventory, switchActiveProject } from '../../connections/state.js';
import { projectState } from '../../../config/project.js';
import { errorText } from '../../../shared/errors.js';

const props = defineProps({
  connection: { type: Object, required: true },
  presetBundle: { type: Object, default: null }
});
const emit = defineEmits([
  'go-dashboard',
  'go-images',
  'go-artifacts',
  'go-projects',
  'go-packages',
  'busy-change'
]);
const hasProject = computed(() => Boolean(projectState.project?.id));
const projects = computed(() => projectState.projects);
const selectedProjectId = computed(() => projectState.project?.id || '');
const switchingProject = ref(false);
const config = props.connection;

async function selectProject(id) {
  if (!id || id === selectedProjectId.value || switchingProject.value) return;
  switchingProject.value = true;
  try {
    await switchActiveProject(id);
    ElMessage.success(`已选择项目「${projectState.project?.name || ''}」`);
  } catch (error) {
    ElMessage.error(errorText(error));
  } finally {
    switchingProject.value = false;
  }
}
const {
  steps,
  activeStep,
  selectedHost,
  isRemote,
  targetLabel,
  hostReady,
  testingSsh,
  settingKey,
  sshMessage,
  sshOk,
  envData,
  envError,
  checkingEnv,
  fixingDockerPermission,
  autoInstalling,
  autoInstallMessage,
  autoInstallPercent,
  autoInstallSteps,
  bundleOptions,
  bundleSelection,
  bundleOptionsLoading,
  bundleOptionsError,
  autoInstallError,
  artifactPicker,
  candidate,
  preparedBundle,
  artifactBusy,
  bundlePlan,
  review,
  reviewError,
  checkingReview,
  reviewTab,
  offlinePackages,
  offlineDir,
  offlineError,
  loadingOfflinePackages,
  localImages,
  localImagesError,
  loadingLocalImages,
  imagePending,
  imageCounts,
  imageNextBlockedReason,
  imagePhase,
  imageProgress,
  imageDiagnostics,
  imageResult,
  importingImages,
  transaction,
  recoveringTransaction,
  executing,
  preflighting,
  preflightPassed,
  preflightMessage,
  backupDatabase,
  projectChange,
  phase,
  operationError,
  diagnostics,
  result,
  busy,
  environmentReady,
  canExecute,
  artifactSelectionIssue,
  artifactChosen,
  artifactPrepared,
  testConnection,
  setupAccess,
  checkEnvironment,
  fixDockerPermission,
  autoInstallDocker,
  selectBundleArch,
  nextStep,
  previousStep,
  loadReview,
  switchInstallDir,
  loadOfflinePackages,
  loadLocalImages,
  importOfflinePackages,
  importLocalImages,
  runPreflight,
  executeDeployment,
  restorePreviousVersion,
  progressStep,
  progressPercent,
  progressMessage,
  elapsedText
} = useDeploymentWizard(config, emit);

const terminalTarget = computed(() => ({
  host: isRemote.value ? config.remoteHost || '' : '',
  port: config.remotePort || 22,
  user: isRemote.value ? config.remoteUser || '' : '',
  keyPath: isRemote.value ? config.remoteKey || null : null
}));
const reviewExpanded = ref(false);
const readyImageCount = computed(
  () => (review.value?.images || []).filter((image) => image.status === 'ready').length
);
const reviewImageTotal = computed(() => (review.value?.images || []).length);
const reviewArtifactTotal = computed(() => (review.value?.artifacts || []).length);
const reviewBlocked = computed(
  () => Boolean(reviewError.value) || !review.value?.ready
);
const reviewVisible = computed(() => reviewExpanded.value || reviewBlocked.value);
const reviewSummaryTitle = computed(() => {
  if (checkingReview.value) return '正在核对部署条件';
  if (reviewError.value) return '核对未完成';
  if (!review.value) return '等待核对';
  return review.value.ready ? '可以开始部署' : '需要先处理阻断项';
});
const reviewSummaryDetail = computed(() => {
  if (checkingReview.value) return '正在检查镜像、制品文件与目标环境';
  if (reviewError.value) return reviewError.value;
  if (!review.value) return '';
  if (!review.value.ready) return imageNextBlockedReason.value || '目标环境尚未就绪';
  const parts = [
    `${readyImageCount.value} / ${reviewImageTotal.value} 个镜像已就绪`,
    reviewArtifactTotal.value
      ? `${reviewArtifactTotal.value} 个制品文件将写入`
      : '无需写入制品文件'
  ];
  const portConflicts = (review.value.ports || []).filter((port) =>
    ['docker', 'busy', 'unknown'].includes(port.status)
  ).length;
  if (portConflicts) parts.push(`${portConflicts} 个端口占用待确认`);
  const warnings = review.value.warnings || [];
  if (warnings.length === 1) parts.push(warnings[0]);
  else if (warnings.length) parts.push(`${warnings.length} 条提示，展开详情查看`);
  return parts.join('，');
});

watch(imageResult, (value) => {
  if (value) reviewExpanded.value = true;
});
watch(preparedBundle, () => {
  reviewExpanded.value = false;
});
</script>

<style scoped>
.wizard-container {
  display: block;
}
.deploy-step {
  display: grid;
  gap: 16px;
}
.review-summary {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 16px;
  flex-wrap: wrap;
  padding: 14px 18px;
  background: var(--panel-bg);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-card);
}
.deploy-summary {
  padding: 0 0 18px;
  background: transparent;
  border: 0;
  border-radius: 0;
  box-shadow: none;
  border-bottom: 1px solid var(--border-color);
}
.deploy-divider {
  margin: 24px 0;
  border-top: 1px solid var(--border-color);
}
.review-summary-main {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.review-summary .field-hint {
  margin: 0;
}
.review-result {
  color: var(--success-color);
  font-size: 12.5px;
}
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
.desc {
  color: var(--text-muted);
  font-size: 12.5px;
  line-height: 1.6;
  margin-bottom: 22px;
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
@media (max-width: 760px) {
  .step-card {
    padding: 20px;
  }
  .step-footer {
    flex-wrap: wrap;
  }
}
</style>
