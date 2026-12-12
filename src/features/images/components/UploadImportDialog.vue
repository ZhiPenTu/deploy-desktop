<template>
  <el-dialog
    :model-value="visible"
    title="上传并导入"
    width="min(560px, calc(100vw - 32px))"
    :close-on-click-modal="!busy"
    :close-on-press-escape="!busy"
    :show-close="!busy"
    @update:model-value="onVisibleChange"
  >
    <el-form label-width="90px" :disabled="busy" @submit.prevent>
      <el-form-item label="目标主机" required>
        <el-select v-model="hostId" placeholder="请选择目标主机" style="width: 100%">
          <el-option
            v-for="host in hosts"
            :key="host.id"
            :value="host.id"
            :label="`${host.name} · ${host.address}`"
          />
        </el-select>
      </el-form-item>
      <el-form-item label="目标目录" required>
        <el-input v-model="bundleDir" placeholder="/opt/deploy/bundle" />
        <div class="field-hint">
          文件会上传到该目录下的 images/，导入成功后从目标机删除，本机离线包保留。
        </div>
      </el-form-item>
      <el-form-item label="离线包">
        <div class="file-list">
          <div v-for="file in files" :key="file.name" class="file-row">
            <span class="file-name">{{ file.name }}</span>
            <span class="file-size">{{ formatSize(file.sizeBytes) }}</span>
          </div>
          <div class="file-summary">
            共 {{ files.length }} 个文件 · {{ formatSize(totalBytes) }}
          </div>
        </div>
      </el-form-item>
    </el-form>
    <template #footer>
      <el-button :disabled="busy" @click="close">取消</el-button>
      <el-button type="primary" :loading="busy" @click="submit">上传并导入</el-button>
    </template>
  </el-dialog>
</template>

<script setup>
import { computed, ref, watch } from 'vue';
import { ElMessage } from 'element-plus';
import { formatSize } from '../../../shared/format.js';

const props = defineProps({
  visible: { type: Boolean, default: false },
  files: { type: Array, default: () => [] },
  hosts: { type: Array, default: () => [] },
  initialHostId: { type: String, default: '' },
  deployDir: { type: String, default: '' },
  busy: Boolean
});

const emit = defineEmits(['update:visible', 'submit']);

const hostId = ref('');
const bundleDir = ref('');

const totalBytes = computed(() =>
  props.files.reduce((sum, file) => sum + (Number(file.sizeBytes) || 0), 0)
);

const defaultBundleDir = () => {
  const base = String(props.deployDir || '').trim().replace(/\/+$/, '');
  return `${base || '/opt/deploy'}/bundle`;
};

const reset = () => {
  const preferred = props.hosts.some((host) => host.id === props.initialHostId)
    ? props.initialHostId
    : props.hosts[0]?.id || '';
  hostId.value = preferred;
  bundleDir.value = defaultBundleDir();
};

const close = () => {
  if (props.busy) return;
  emit('update:visible', false);
};

const onVisibleChange = (value) => {
  if (value) return;
  close();
};

const submit = () => {
  if (props.busy) return;
  if (!props.hosts.some((host) => host.id === hostId.value)) {
    ElMessage.warning('请选择目标主机');
    return;
  }
  const dir = bundleDir.value.trim().replace(/\/+$/, '');
  if (!dir) {
    ElMessage.warning('请填写目标目录');
    return;
  }
  emit('submit', { hostId: hostId.value, bundleDir: dir });
};

watch(
  () => props.visible,
  (visible) => {
    if (visible) reset();
  }
);

watch(
  () => props.hosts,
  () => {
    if (props.visible) reset();
  }
);
</script>

<style scoped>
.field-hint {
  margin-top: 6px;
  font-size: 11px;
  line-height: 1.55;
  color: var(--text-muted);
}

.file-list {
  width: 100%;
  max-height: 168px;
  overflow: auto;
  padding: 10px 12px;
  border: 1px solid var(--border-color);
  border-radius: var(--radius-sm);
  background: var(--panel-subtle);
}

.file-row {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 12px;
  font-size: 12px;
  line-height: 1.8;
}

.file-name {
  overflow-wrap: anywhere;
}

.file-size {
  flex: none;
  color: var(--text-muted);
  font-size: 11px;
}

.file-summary {
  margin-top: 6px;
  padding-top: 6px;
  border-top: 1px solid var(--border-color);
  font-size: 11px;
  color: var(--text-muted);
}
</style>
