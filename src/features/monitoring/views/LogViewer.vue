<template>
  <div class="log-viewer-view">
    <div class="page-header">
      <div>
        <h2 class="page-title">容器日志诊断</h2>
        <p class="page-subtitle">查看核心服务实时输出，按关键字过滤并复制日志内容</p>
      </div>
      <div class="header-actions">
        <el-button @click="$emit('go-projects')">
          <el-icon><ArrowLeft /></el-icon>
          <span>返回项目</span>
        </el-button>
      </div>
    </div>

    <div class="log-toolbar card-surface">
      <div class="controls-left">
        <el-select
          v-model="selectedContainer"
          placeholder="选择容器"
          :loading="loadingContainers"
          style="width: 280px"
          @change="fetchLogs"
        >
          <el-option
            v-for="c in containerOptions"
            :key="c.name"
            :label="c.label && c.label !== c.name ? `${c.name} (${c.label})` : c.name"
            :value="c.name"
          />
        </el-select>

        <el-select v-model="tailLines" style="width: 120px" @change="fetchLogs">
          <el-option label="最新 100 行" :value="100" />
          <el-option label="最新 300 行" :value="300" />
          <el-option label="最新 500 行" :value="500" />
          <el-option label="最新 1000 行" :value="1000" />
        </el-select>

        <el-input
          v-model="searchKeyword"
          placeholder="过滤日志关键字..."
          clearable
          :prefix-icon="Search"
          style="width: 220px"
        />
      </div>

      <div class="controls-right">
        <el-switch v-model="autoRefresh" active-text="自动刷新 (3s)" @change="handleAutoRefreshChange" />
        <el-button type="primary" :loading="loading" @click="fetchLogs">
          <el-icon><Refresh /></el-icon>
          <span>刷新</span>
        </el-button>
        <el-button @click="copyLogs">
          <el-icon><CopyDocument /></el-icon>
          <span>复制日志</span>
        </el-button>
      </div>
    </div>

    <div class="terminal-container">
      <div class="terminal-bar">
        <span class="dot red"></span>
        <span class="dot yellow"></span>
        <span class="dot green"></span>
        <span class="bar-title">docker logs --tail {{ tailLines }} {{ selectedContainer }}</span>
      </div>
      <div class="terminal-body" ref="termBody">
        <pre v-if="filteredLogs">{{ filteredLogs }}</pre>
        <div v-else class="empty-tip">{{ emptyTip }}</div>
      </div>
    </div>
  </div>
</template>

<script setup>
import { ref, computed, onMounted, onScopeDispose, nextTick, watch } from 'vue';
import { ElMessage } from 'element-plus';
import { ArrowLeft, CopyDocument, Refresh, Search } from '@element-plus/icons-vue';
import {
  getContainersStatus,
  getRemoteContainersStatus,
  getServiceLogs,
  getRemoteServiceLogs
} from '../../../api/tauri.js';
import { serviceOptions } from '../../../config/cluster.js';
import { createRequestScope } from '../../../shared/async/requestScope.js';

const props = defineProps({
  connection: {
    type: Object,
    required: true
  },
  initialContainer: {
    type: String,
    default: ''
  }
});

defineEmits(['go-projects']);

const isRemote = computed(() => props.connection.mode === 'remote');
const discoveredContainers = ref([]);
const loadingContainers = ref(false);

const containerOptions = computed(() => {
  const configured = serviceOptions();
  const seen = new Set(configured.map((item) => item.name));
  const merged = [...configured];
  for (const item of discoveredContainers.value) {
    const name = String(item?.name || '').trim();
    if (!name || seen.has(name)) continue;
    seen.add(name);
    merged.push({
      name,
      label: item.service_key || name
    });
  }
  const initial = String(props.initialContainer || '').trim();
  if (initial && !seen.has(initial)) {
    merged.unshift({ name: initial, label: initial });
  }
  return merged;
});

const selectedContainer = ref(props.initialContainer || '');
const tailLines = ref(300);
const searchKeyword = ref('');
const rawLogs = ref('');
const loading = ref(false);
const autoRefresh = ref(false);
const termBody = ref(null);
let timer = null;
const logRequests = createRequestScope();
const containerRequests = createRequestScope();

let appliedInitial = '';
watch(
  () => props.initialContainer,
  (initial) => {
    const preferred = String(initial || '').trim();
    appliedInitial = preferred;
    if (preferred) selectedContainer.value = preferred;
  },
  { immediate: true }
);

watch(
  containerOptions,
  (options) => {
    if (appliedInitial && options.some((option) => option.name === appliedInitial)) {
      if (!selectedContainer.value) {
        selectedContainer.value = appliedInitial;
      }
      return;
    }
    if (!options.some((option) => option.name === selectedContainer.value)) {
      selectedContainer.value = options[0]?.name || '';
    }
  },
  { immediate: true }
);

const connectionSignature = computed(() =>
  [
    props.connection.mode,
    props.connection.remoteHost,
    props.connection.remotePort,
    props.connection.remoteUser,
    props.connection.remoteKey,
    props.connection.installDir
  ].join('|')
);

watch(connectionSignature, async () => {
  autoRefresh.value = false;
  handleAutoRefreshChange(false);
  discoveredContainers.value = [];
  rawLogs.value = '';
  selectedContainer.value = String(props.initialContainer || '').trim();
  await loadContainers();
  await fetchLogs();
});

const filteredLogs = computed(() => {
  if (!searchKeyword.value.trim()) return rawLogs.value;
  const kw = searchKeyword.value.toLowerCase();
  return rawLogs.value
    .split('\n')
    .filter((line) => line.toLowerCase().includes(kw))
    .join('\n');
});

const emptyTip = computed(() => {
  if (filteredLogs.value) return '';
  if (loadingContainers.value) return '正在读取目标容器列表...';
  if (!selectedContainer.value) return '当前部署目录未检测到容器，请确认服务已启动后点击刷新';
  if (searchKeyword.value.trim()) {
    return rawLogs.value.trim() ? '没有匹配该关键字的日志，可调整关键字后重试' : '暂无日志或该容器尚未产生输出';
  }
  return '暂无日志或该容器尚未产生输出';
});

const loadContainers = async () => {
  const ticket = containerRequests.begin();
  loadingContainers.value = true;
  try {
    const items = isRemote.value
      ? await getRemoteContainersStatus(
          props.connection.remoteHost,
          props.connection.remotePort,
          props.connection.remoteUser,
          props.connection.remoteKey || null,
          props.connection.installDir
        )
      : await getContainersStatus();
    if (!containerRequests.isCurrent(ticket)) return;
    discoveredContainers.value = (items || []).filter(
      (item) => item?.name && item.state !== 'not_created'
    );
  } catch {
    if (!containerRequests.isCurrent(ticket)) return;
    discoveredContainers.value = [];
  } finally {
    if (containerRequests.isCurrent(ticket)) loadingContainers.value = false;
  }
};

const fetchLogs = async () => {
  if (!selectedContainer.value) {
    await loadContainers();
  }
  const container = String(selectedContainer.value || '').trim();
  if (!container) {
    rawLogs.value = '';
    return;
  }
  const ticket = logRequests.begin();
  loading.value = true;
  try {
    const response = isRemote.value
      ? await getRemoteServiceLogs(
          props.connection.remoteHost,
          props.connection.remotePort,
          props.connection.remoteUser,
          props.connection.remoteKey || null,
          container,
          tailLines.value
        )
      : await getServiceLogs(container, tailLines.value);
    if (!logRequests.isCurrent(ticket)) return;
    rawLogs.value = response;
    await nextTick();
    if (logRequests.isCurrent(ticket) && termBody.value) {
      termBody.value.scrollTop = termBody.value.scrollHeight;
    }
  } catch (e) {
    if (!logRequests.isCurrent(ticket)) return;
    rawLogs.value = isRemote.value
      ? '无法读取远程日志，请连接对应局域网或 VPN，并检查 SSH 凭证后刷新。'
      : '无法读取日志，请检查本机 Docker 和目标容器后刷新。';
    autoRefresh.value = false;
    handleAutoRefreshChange(false);
  } finally {
    if (logRequests.isCurrent(ticket)) loading.value = false;
  }
};

const handleAutoRefreshChange = (val) => {
  if (timer) clearInterval(timer);
  timer = null;
  if (val) {
    timer = setInterval(() => { if (!loading.value) fetchLogs(); }, 3000);
  }
};

const copyLogs = async () => {
  const content = filteredLogs.value;
  if (!content.trim()) {
    ElMessage.warning('当前没有可复制的日志');
    return;
  }
  try {
    await navigator.clipboard.writeText(content);
    ElMessage.success(searchKeyword.value.trim() ? '已复制当前筛选结果' : '日志已复制到剪贴板');
  } catch (e) {
    ElMessage.error('复制失败，请检查系统剪贴板权限后重试');
  }
};

onMounted(async () => {
  await loadContainers();
  await fetchLogs();
});

onScopeDispose(() => {
  logRequests.dispose();
  containerRequests.dispose();
  if (timer) clearInterval(timer);
});
</script>

<style scoped>
.log-viewer-view {
  padding: 24px 32px 36px;
  height: 100%;
  display: flex;
  flex-direction: column;
  box-sizing: border-box;
  overflow: hidden;
}

.log-toolbar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  margin-bottom: 16px;
  gap: 16px;
  padding: 14px 18px;
  flex-wrap: wrap;
}

.controls-left, .controls-right {
  display: flex;
  align-items: center;
  gap: 12px;
}

.terminal-container {
  flex: 1;
  min-height: 0;
  background-color: #0b1120;
  border: 1px solid #1e293b;
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  box-shadow: var(--shadow-raised);
}

.terminal-bar {
  height: 38px;
  background-color: #0f172a;
  border-bottom: 1px solid #1e293b;
  display: flex;
  align-items: center;
  padding: 0 16px;
  gap: 8px;
}

.dot {
  width: 10px;
  height: 10px;
  border-radius: 50%;
}

.dot.red { background-color: #ef4444; }
.dot.yellow { background-color: #f59e0b; }
.dot.green { background-color: #10b981; }

.bar-title {
  font-size: 11.5px;
  color: #94a3b8;
  font-family: ui-monospace, "SFMono-Regular", Menlo, Monaco, Consolas, monospace;
  margin-left: 8px;
}

.terminal-body {
  flex: 1;
  padding: 18px;
  overflow-y: auto;
  font-family: ui-monospace, "SFMono-Regular", Menlo, Monaco, Consolas, monospace;
  font-size: 12px;
  line-height: 1.6;
  color: #e2e8f0;
}

pre {
  margin: 0;
  white-space: pre-wrap;
  word-break: break-all;
}

.empty-tip {
  color: #64748b;
  text-align: center;
  margin-top: 50px;
  font-size: 12.5px;
}
</style>