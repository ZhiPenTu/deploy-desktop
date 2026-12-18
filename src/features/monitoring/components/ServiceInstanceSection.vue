<template>
  <div class="section-head">
    <h3>服务实例</h3>
    <span>{{ runningCount }} 个运行中，共 {{ containers.length }} 个服务</span>
  </div>

  <div
    v-if="containers.length || loading"
    class="card-surface instance-table-card"
    :class="{ 'is-loading': loading }"
    v-loading="loading"
    element-loading-text="正在读取容器状态"
  >
    <el-table :data="containers" row-key="name" size="small" class="instance-table">
      <el-table-column label="服务 / 容器" min-width="200">
        <template #default="{ row }">
          <div class="c-ident">
            <span class="c-icon" :class="row.state === 'running' ? 'is-running' : 'is-stopped'">
              <el-icon><Platform /></el-icon>
            </span>
            <div class="title-wrap">
              <span class="c-name" :title="row.name">{{ row.name }}</span>
              <span class="c-role">{{ roleDesc(row.service_key) }}</span>
            </div>
          </div>
        </template>
      </el-table-column>

      <el-table-column label="状态" width="96">
        <template #default="{ row }">
          <span class="status-pill" :class="statusClass(row)">{{ statusText(row) }}</span>
        </template>
      </el-table-column>

      <el-table-column label="运行状态" min-width="126">
        <template #default="{ row }">
          <span class="status-text">{{ row.status_text || '未运行' }}</span>
        </template>
      </el-table-column>

      <el-table-column label="端口映射" min-width="155">
        <template #default="{ row }">
          <code v-if="row.ports" class="cell-code" :title="row.ports">{{ row.ports }}</code>
          <span v-else class="muted">—</span>
        </template>
      </el-table-column>

      <el-table-column label="镜像版本" min-width="135">
        <template #default="{ row }">
          <code v-if="row.image" class="cell-code image-code" :title="row.image">{{ row.image }}</code>
          <span v-else class="muted">—</span>
        </template>
      </el-table-column>

      <el-table-column label="操作" width="156" fixed="right" align="right">
        <template #default="{ row }">
          <div class="row-actions">
            <el-button size="small" text :disabled="operating" @click="$emit('restart', row.service_key)">
              重启服务
            </el-button>
            <el-button size="small" text type="primary" @click="$emit('view-log', row.name)">
              查看日志
            </el-button>
          </div>
        </template>
      </el-table-column>
    </el-table>
  </div>

  <div v-else class="cluster-empty">
    <span class="cluster-empty-title">未读取到服务实例</span>
    <span class="cluster-empty-hint">
      {{ readError ? '请确认监控主机可连接后重试。' : '请刷新状态重试，若仍无数据，请确认该主机已完成部署。' }}
    </span>
  </div>
</template>

<script setup>
import { Platform } from '@element-plus/icons-vue';

const props = defineProps({
  containers: {
    type: Array,
    required: true
  },
  loading: {
    type: Boolean,
    default: false
  },
  operating: {
    type: Boolean,
    default: false
  },
  runningCount: {
    type: Number,
    default: 0
  },
  readError: {
    type: String,
    default: ''
  },
  roleMap: {
    type: Object,
    default: () => ({})
  }
});

defineEmits(['restart', 'view-log']);

const roleDesc = (key) => props.roleMap[key] || '系统组件';

const statusText = (c) => {
  if (c.health === 'healthy') return 'HEALTHY';
  if (c.health === 'unhealthy') return 'UNHEALTHY';
  return (c.state || 'unknown').toUpperCase();
};

const statusClass = (c) => {
  if (c.health === 'healthy') return 'good';
  if (c.health === 'unhealthy') return 'bad';
  return c.state === 'running' ? 'info' : 'bad';
};
</script>

<style scoped>
.section-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  margin-bottom: 14px;
}

.section-head h3 {
  font-size: 15px;
  font-weight: 650;
  color: var(--text-main);
}

.section-head span {
  font-size: 12px;
  color: var(--text-muted);
}

.instance-table-card {
  padding: 6px 8px;
  overflow: hidden;
}

.instance-table-card.is-loading {
  min-height: 140px;
}

.instance-table {
  width: 100%;
  background: transparent;
}

.c-ident {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}

.c-icon {
  width: 28px;
  height: 28px;
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: var(--radius-sm);
  background: var(--surface-muted);
  color: var(--text-secondary);
  font-size: 14px;
}

.c-icon.is-running {
  background: var(--success-soft);
  color: var(--success-color);
}

.title-wrap {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.c-name {
  font-size: 12.5px;
  font-weight: 600;
  color: var(--text-main);
  font-family: ui-monospace, "SFMono-Regular", Menlo, Monaco, Consolas, monospace;
  line-height: 1.4;
  overflow-wrap: anywhere;
}

.c-role {
  margin-top: 1px;
  font-size: 11px;
  color: var(--text-muted);
}

.status-pill {
  display: inline-block;
  padding: 2px 9px;
  border-radius: 999px;
  font-size: 10.5px;
  font-weight: 600;
  letter-spacing: 0.02em;
}

.status-pill.good {
  color: var(--success-color);
  background: var(--success-soft);
}

.status-pill.info {
  color: var(--primary-color);
  background: var(--primary-soft);
}

.status-pill.bad {
  color: var(--danger-color);
  background: var(--danger-soft);
}

.status-text {
  font-size: 12px;
  color: var(--text-main);
}

.cell-code {
  display: block;
  font-size: 11.5px;
  font-family: ui-monospace, "SFMono-Regular", Menlo, Monaco, Consolas, monospace;
  color: var(--text-secondary);
  line-height: 1.5;
  overflow-wrap: anywhere;
}

.image-code {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  max-width: 100%;
}

.muted {
  color: var(--text-muted);
  font-size: 12px;
}

.row-actions {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 2px;
}

.cluster-empty {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 8px;
  min-height: 140px;
  padding: 28px;
  text-align: center;
  background: var(--panel-bg);
  border: 1px dashed var(--border-color);
  border-radius: var(--radius-md);
}

.cluster-empty-title {
  font-size: 13.5px;
  font-weight: 600;
  color: var(--text-main);
}

.cluster-empty-hint {
  font-size: 12px;
  color: var(--text-muted);
}
</style>
