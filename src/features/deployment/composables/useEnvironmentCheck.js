import { computed, ref } from 'vue';
import { ElMessageBox } from 'element-plus';
import {
  checkLocalEnv,
  checkRemoteEnv,
  installDockerEngineAuto,
  installOfflineDockerEngine,
  installRemoteDockerEngine
} from '../../../api/tauri.js';
import { failureText } from '../domain/errors.js';

/**
 * 目标环境的检测与 Docker 安装。
 * 检测结果只反映一次请求，返回 invalidate/dispose 用于作废仍在途的旧结果。
 */
export function useEnvironmentCheck({ config, isRemote, targetLabel, desktopGuard, onInvalidateReview }) {
  const envData = ref(null);
  const envError = ref('');
  const checkingEnv = ref(false);
  const installingDocker = ref(false);
  const autoInstalling = ref(false);
  const autoInstallMessage = ref('');
  const autoInstallPercent = ref(0);
  const autoInstallSteps = ref([]);
  const autoInstallError = ref('');

  let envRevision = 0;
  let disposed = false;

  const environmentReady = computed(() =>
    Boolean(envData.value?.docker_running && envData.value?.compose_installed && !envError.value)
  );

  async function checkEnvironment() {
    const current = ++envRevision;
    checkingEnv.value = true;
    envError.value = '';
    envData.value = null;
    onInvalidateReview?.();
    try {
      desktopGuard();
      const response = isRemote.value
        ? await checkRemoteEnv(
            config.remoteHost,
            config.remotePort,
            config.remoteUser,
            config.remoteKey || null
          )
        : await checkLocalEnv(config.installDir);
      if (current === envRevision && !disposed) envData.value = response;
    } catch (error) {
      if (current === envRevision && !disposed) envError.value = failureText(error, '环境检测');
    } finally {
      if (current === envRevision && !disposed) checkingEnv.value = false;
    }
  }

  async function installDocker(sourceDir) {
    try {
      await ElMessageBox.confirm(
        `将在 ${targetLabel.value} 安装并启动 Docker 引擎，可能修改系统服务配置。`,
        '确认安装 Docker',
        { type: 'warning', confirmButtonText: '安装', cancelButtonText: '取消' }
      );
    } catch {
      return;
    }
    installingDocker.value = true;
    try {
      desktopGuard();
      const mediaDir = typeof sourceDir === 'string' && sourceDir ? sourceDir : config.mediaDir;
      const response = isRemote.value
        ? await installRemoteDockerEngine(
            config.remoteHost,
            config.remotePort,
            config.remoteUser,
            config.remoteKey || null,
            mediaDir
          )
        : await installOfflineDockerEngine(mediaDir);
      if (!response.success) throw new Error(response.error_message || 'Docker 安装失败');
      await checkEnvironment();
    } catch (error) {
      envError.value = failureText(error, '安装 Docker');
    } finally {
      installingDocker.value = false;
    }
  }

  /**
   * 一键安装：自动识别目标架构、准备离线包、传输并安装，结束后重新检测环境。
   */
  async function autoInstallDocker() {
    try {
      await ElMessageBox.confirm(
        `将自动识别 ${targetLabel.value} 的架构，准备对应的 Docker 与 Compose 离线包并完成安装，可能修改系统服务配置。`,
        '一键安装 Docker',
        { type: 'warning', confirmButtonText: '开始安装', cancelButtonText: '取消' }
      );
    } catch {
      return;
    }
    autoInstalling.value = true;
    autoInstallError.value = '';
    autoInstallSteps.value = [];
    autoInstallMessage.value = '正在检测目标主机架构';
    autoInstallPercent.value = 0;
    try {
      desktopGuard();
      const response = await installDockerEngineAuto(
        isRemote.value
          ? {
              host: config.remoteHost,
              port: config.remotePort,
              user: config.remoteUser,
              keyPath: config.remoteKey || null,
              mediaDir: config.mediaDir || null
            }
          : { mediaDir: config.mediaDir || null },
        (event) => {
          autoInstallMessage.value = event?.message || '';
          const total = Number(event?.total) || 0;
          const downloaded = Number(event?.downloaded) || 0;
          if (total > 0) {
            autoInstallPercent.value = Math.min(99, Math.round((downloaded / total) * 100));
          }
        }
      );
      autoInstallSteps.value = response?.steps || [];
      if (!response?.success) {
        const failed = (response?.steps || []).find((step) => step.status === 'failed');
        autoInstallError.value =
          failed?.message || response?.errorMessage || 'Docker 安装未完成';
        envError.value = `安装 Docker 失败：${autoInstallError.value}`;
        return;
      }
      autoInstallPercent.value = 100;
      autoInstallMessage.value = '安装完成，正在重新检测';
      await checkEnvironment();
    } catch (error) {
      autoInstallError.value = failureText(error, '安装 Docker');
      envError.value = autoInstallError.value;
    } finally {
      autoInstalling.value = false;
    }
  }

  function invalidate() {
    envRevision += 1;
  }

  function dispose() {
    disposed = true;
    envRevision += 1;
  }

  return {
    envData,
    envError,
    checkingEnv,
    installingDocker,
    autoInstalling,
    autoInstallMessage,
    autoInstallPercent,
    autoInstallSteps,
    autoInstallError,
    environmentReady,
    checkEnvironment,
    installDocker,
    autoInstallDocker,
    invalidate,
    dispose
  };
}
