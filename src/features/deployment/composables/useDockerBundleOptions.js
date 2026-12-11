import { computed, ref } from 'vue';
import { listDockerBundleArchitectures } from '../../../api/tauri.js';

const ARCH_ALIASES = { amd64: 'x86_64', arm64: 'aarch64' };

export function normalizeBundleArch(value) {
  const raw = String(value || '').trim().toLowerCase();
  return ARCH_ALIASES[raw] || raw;
}

export function bundleKey(arch, version) {
  return `${normalizeBundleArch(arch)}@${String(version || '').trim()}`;
}

/**
 * 离线包版本候选与缓存状态。
 * 数据来自后端在线版本列表与本地缓存；下拉框里直接显示版本与可下载/已下载。
 */
export function useDockerBundleOptions() {
  const options = ref([]);
  const arch = ref('');
  const version = ref('');
  const loading = ref(false);
  const error = ref('');

  const selection = computed(() => bundleKey(arch.value, version.value));
  const selected = computed(
    () => options.value.find((item) => bundleKey(item.arch, item.version) === selection.value) || null
  );

  function pick(preferredArch, preferredVersion, defaultArch, defaultVersion) {
    const wantedArch = normalizeBundleArch(preferredArch);
    const wantedVersion = String(preferredVersion || '').trim();
    if (options.value.some((item) => bundleKey(item.arch, item.version) === selection.value)) {
      return; // 保留用户当前选择
    }
    const exact = options.value.find(
      (item) => item.arch === wantedArch && item.version === wantedVersion
    );
    if (exact) {
      arch.value = exact.arch;
      version.value = exact.version;
      return;
    }
    // 没指定版本时优先使用默认版本，而不是在线列表里的最新版本。
    const preferredDefault = options.value.find(
      (item) => item.arch === wantedArch && item.version === defaultVersion
    );
    if (!wantedVersion && preferredDefault) {
      arch.value = preferredDefault.arch;
      version.value = preferredDefault.version;
      return;
    }
    const sameArch = options.value.find((item) => item.arch === wantedArch);
    if (sameArch) {
      arch.value = sameArch.arch;
      version.value = sameArch.version;
      return;
    }
    const fallback = options.value.find(
      (item) => item.arch === normalizeBundleArch(defaultArch) && item.version === defaultVersion
    );
    const first = fallback || options.value[0];
    arch.value = first?.arch || '';
    version.value = first?.version || '';
  }

  async function load(preferredArch = '', preferredVersion = '') {
    if (loading.value) return;
    loading.value = true;
    error.value = '';
    try {
      const response = await listDockerBundleArchitectures();
      options.value = (response?.architectures || []).map((item) => ({ ...item }));
      if (!options.value.length) {
        error.value = '未获取到可用的离线包版本';
        return;
      }
      pick(
        preferredArch || arch.value,
        preferredVersion || version.value,
        response?.defaultArch || '',
        response?.defaultVersion || ''
      );
    } catch (failure) {
      options.value = [];
      error.value = String(failure?.message || failure || '读取离线包状态失败');
    } finally {
      loading.value = false;
    }
  }

  function selectArch(value) {
    const item = options.value.find((option) => bundleKey(option.arch, option.version) === value);
    if (!item) return;
    arch.value = item.arch;
    version.value = item.version;
  }

  function markDownloaded(archName, engineVersion, sizeBytes) {
    const key = bundleKey(archName, engineVersion);
    options.value = options.value.map((item) =>
      bundleKey(item.arch, item.version) === key
        ? { ...item, downloaded: true, sizeBytes: Number(sizeBytes) || item.sizeBytes }
        : item
    );
  }

  return {
    options,
    arch,
    version,
    selection,
    selected,
    loading,
    error,
    load,
    selectArch,
    markDownloaded
  };
}
