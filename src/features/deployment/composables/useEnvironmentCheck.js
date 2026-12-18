import { computed, ref } from 'vue';
import { ElMessage, ElMessageBox } from 'element-plus';
import {
  checkLocalEnv,
  checkRemoteEnv,
  fixLocalDockerPermission,
  installDockerEngineAuto,
  predownloadDockerBundle
} from '../../../api/tauri.js';
import { failureText } from '../domain/errors.js';
import { useDockerBundleOptions } from './useDockerBundleOptions.js';

/**
 * 目标环境的检测与 Docker 安装。
 * 检测结果只反映一次请求，返回 invalidate/dispose 用于作废仍在途的旧结果。
 */
export function useEnvironmentCheck({ config, isRemote, targetLabel, desktopGuard, onInvalidateReview }) {
  const envData = ref(null);
  const envError = ref('');
  const checkingEnv = ref(false);
  const fixingDockerPermission = ref(false);
  const autoInstalling = ref(false);
  const autoInstallMessage = ref('');
  const autoInstallPercent = ref(0);
  const autoInstallSteps = ref([]);
  const autoInstallError = ref('');
  const predownloading = ref(false);
  const predownloadMessage = ref('');
  const predownloadPercent = ref(0);
  const predownloadError = ref('');
  const bundleOptions = useDockerBundleOptions();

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
      if (current === envRevision && !disposed) {
        envData.value = response;
        await bundleOptions.load(response?.arch || '');
      }
    } catch (error) {
      if (current === envRevision && !disposed) envError.value = failureText(error, '环境检测');
    } finally {
      if (current === envRevision && !disposed) checkingEnv.value = false;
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
      const runInstall = async (sudoPassword = null) =>
        await installDockerEngineAuto(
          isRemote.value
            ? {
                host: config.remoteHost,
                port: config.remotePort,
                user: config.remoteUser,
                keyPath: config.remoteKey || null,
                arch: bundleOptions.arch.value || null,
                engineVersion: bundleOptions.version.value || null,
                sudoPassword
              }
            : {
                arch: bundleOptions.arch.value || null,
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
            `目标主机当前用户（${config.remoteUser || '非 root'}）需要 sudo 密码才能安装 Docker。请输入该用户的登录密码继续安装：`,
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
          // 用户取消输入密码，保留原有失败提示
        }
      }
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

  /**
   * 提前下载：按目标架构把离线包保存到本机默认位置。
   * 之后即使本机没有网络，一键安装也会直接使用这份离线包。
   */
  async function predownloadDocker() {
    if (predownloading.value || autoInstalling.value) return;
    predownloading.value = true;
    predownloadError.value = '';
    predownloadMessage.value = '正在检测目标主机架构';
    predownloadPercent.value = 0;
    try {
      desktopGuard();
      const response = await predownloadDockerBundle(
        isRemote.value
          ? {
              host: config.remoteHost,
              port: config.remotePort,
              user: config.remoteUser,
              keyPath: config.remoteKey || null,
              arch: bundleOptions.arch.value || null,
              engineVersion: bundleOptions.version.value || null
            }
          : {
              arch: bundleOptions.arch.value || null,
              engineVersion: bundleOptions.version.value || null
            },
        (event) => {
          predownloadMessage.value = event?.message || '';
          const total = Number(event?.total) || 0;
          const downloaded = Number(event?.downloaded) || 0;
          if (total > 0) {
            predownloadPercent.value = Math.min(99, Math.round((downloaded / total) * 100));
          }
        }
      );
      predownloadPercent.value = 100;
      predownloadMessage.value = `离线包已准备完成（${response?.arch || ''} Docker ${response?.version || ''}），无网络时可直接一键安装`;
      bundleOptions.markDownloaded(response?.arch, response?.version, response?.sizeBytes);
    } catch (error) {
      predownloadError.value = failureText(error, '提前下载离线包');
      predownloadMessage.value = '';
    } finally {
      predownloading.value = false;
    }
  }

  async function fixDockerPermission() {
    if (fixingDockerPermission.value || isRemote.value) return;
    fixingDockerPermission.value = true;
    envError.value = '';
    try {
      desktopGuard();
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
      await checkEnvironment();
    } catch (error) {
      envError.value = failureText(error, '修复本机 Docker 权限', { remote: false });
    } finally {
      fixingDockerPermission.value = false;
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
    fixingDockerPermission,
    autoInstalling,
    autoInstallMessage,
    autoInstallPercent,
    autoInstallSteps,
    autoInstallError,
    predownloading,
    predownloadMessage,
    predownloadPercent,
    predownloadError,
    bundleOptions: bundleOptions.options,
    bundleArch: bundleOptions.arch,
    bundleVersion: bundleOptions.version,
    bundleSelection: bundleOptions.selection,
    bundleOptionsLoading: bundleOptions.loading,
    bundleOptionsError: bundleOptions.error,
    selectBundleArch: bundleOptions.selectArch,
    environmentReady,
    checkEnvironment,
    fixDockerPermission,
    autoInstallDocker,
    predownloadDocker,
    invalidate,
    dispose
  };
}
