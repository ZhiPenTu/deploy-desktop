import { ref } from 'vue';
import { listDockerBundleArchitectures } from '../../../api/tauri.js';

const ARCH_ALIASES = { amd64: 'x86_64', arm64: 'aarch64' };

export function normalizeBundleArch(value) {
  const raw = String(value || '').trim().toLowerCase();
  return ARCH_ALIASES[raw] || raw;
}

/**
 * 离线包架构候选与缓存状态。
 * 「提前下载」与「一键安装」共用这份列表，下拉框里直接显示可下载或已下载。
 */
export function useDockerBundleOptions() {
  const options = ref([]);
  const arch = ref('');
  const loading = ref(false);
  const error = ref('');

  function pick(preferred, fallback) {
    // 已选架构仍然有效时保留用户选择，避免每次重新检测都被目标架构覆盖。
    if (options.value.some((item) => item.arch === arch.value)) return;
    const wanted = normalizeBundleArch(preferred);
    if (wanted && options.value.some((item) => item.arch === wanted)) {
      arch.value = wanted;
      return;
    }
    const next = normalizeBundleArch(fallback);
    arch.value = options.value.some((item) => item.arch === next)
      ? next
      : options.value[0]?.arch || '';
  }

  async function load(preferred = '') {
    if (loading.value) return;
    loading.value = true;
    error.value = '';
    try {
      const response = await listDockerBundleArchitectures();
      options.value = (response?.architectures || []).map((item) => ({ ...item }));
      if (!options.value.length) {
        error.value = '未获取到可用的离线包架构';
        return;
      }
      pick(preferred || arch.value, response?.defaultArch || '');
    } catch (failure) {
      options.value = [];
      error.value = String(failure?.message || failure || '读取离线包状态失败');
    } finally {
      loading.value = false;
    }
  }

  function markDownloaded(archName, sizeBytes) {
    const target = normalizeBundleArch(archName);
    options.value = options.value.map((item) =>
      item.arch === target
        ? {
            ...item,
            downloaded: true,
            sizeBytes: Number(sizeBytes) || item.sizeBytes
          }
        : item
    );
  }

  function selectArch(value) {
    const next = normalizeBundleArch(value);
    if (options.value.some((item) => item.arch === next)) arch.value = next;
  }

  return { options, arch, loading, error, load, selectArch, markDownloaded };
}
