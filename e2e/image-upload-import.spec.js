import { expect, test } from '@playwright/test';
import { remoteHost, sshCredential, useDesktopBackend } from './support/desktop.js';

const project = {
  id: 'project-image-upload',
  name: '测试项目',
  hostId: remoteHost.id,
  installDir: '/opt/demo',
  sourceId: ''
};

const offlineDir = '/var/lib/deploy/offline';

const offlinePackages = [
  {
    name: 'web-1.2.0.tar',
    sizeBytes: 2048,
    modifiedMs: 1_760_000_000_000,
    imageRefs: ['demo/web:1.2.0']
  },
  {
    name: 'api-1.2.0.tar',
    sizeBytes: 4096,
    modifiedMs: 1_760_000_000_000,
    imageRefs: ['demo/api:1.2.0']
  }
];

const openPackagesTab = async (page) => {
  await page.goto('/');
  await page.locator('.nav-menu .nav-item', { hasText: '镜像与离线包' }).click();
  await page.getByRole('tab', { name: '离线包列表' }).click();
};

const packagesPanel = (page) =>
  page.locator('.image-card', { has: page.getByRole('heading', { name: '离线镜像包' }) });

test('离线包列表可上传到目标主机并导入，成功后删除目标机 tar', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [remoteHost],
    credentials: [sshCredential],
    projects: [project],
    activeProjectId: project.id,
    offlineDir,
    offlinePackages
  });

  await openPackagesTab(page);

  await expect(page.getByRole('tab', { name: '远程分发' })).toHaveCount(0);

  const panel = packagesPanel(page);
  const uploadButton = panel.getByRole('button', { name: '上传并导入' });
  await expect(uploadButton).toBeVisible();
  await expect(uploadButton).toBeDisabled();

  const rows = panel.locator('.el-table__row');
  await rows.first().locator('.el-checkbox').click();
  await rows.nth(1).locator('.el-checkbox').click();
  await expect(panel.locator('.selection-hint')).toHaveText('已选择 2 个离线包');
  await expect(uploadButton).toBeEnabled();

  await uploadButton.click();

  const dialog = page.getByRole('dialog', { name: '上传并导入' });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('web-1.2.0.tar');
  await expect(dialog).toContainText('api-1.2.0.tar');
  await expect(dialog.locator('.el-form-item', { hasText: '目标主机' })).toContainText(
    '测试服务器 · 192.0.2.10'
  );
  await expect(
    dialog.locator('.el-form-item', { hasText: '目标目录' }).locator('input')
  ).toHaveValue('/opt/demo/bundle');

  await dialog.getByRole('button', { name: '上传并导入' }).click();

  await expect(dialog).toBeHidden();
  const resultDialog = page.locator('.el-dialog').filter({ hasText: '已导入 2 个离线包并删除目标机 tar' });
  await expect(resultDialog).toBeVisible();
  await expect(resultDialog).toContainText('已删除目标机镜像包');

  const calls = await page.evaluate(() => window.__deployTestCalls);
  const upload = calls.find((call) => call.command === 'upload_remote_image_bundle');
  expect(upload.args).toMatchObject({
    host: '192.0.2.10',
    port: 2222,
    user: 'deploy',
    keyPath: sshCredential.privateKeyPath,
    localDir: offlineDir,
    remoteBundleDir: '/opt/demo/bundle',
    files: ['web-1.2.0.tar', 'api-1.2.0.tar'],
    overwrite: true
  });

  const imports = calls.filter((call) => call.command === 'import_remote_image_bundle');
  expect(imports.map((call) => call.args.files[0])).toEqual(['web-1.2.0.tar', 'api-1.2.0.tar']);

  const removals = calls.filter((call) => call.command === 'remove_remote_image_files');
  expect(removals.map((call) => call.args.files[0])).toEqual(['web-1.2.0.tar', 'api-1.2.0.tar']);
  expect(removals.every((call) => call.args.remoteBundleDir === '/opt/demo/bundle')).toBe(true);

  expect(problems).toEqual([]);
});

test('上传并导入弹窗可切换目标主机', async ({ page }) => {
  const standbyHost = {
    ...remoteHost,
    id: 'host-standby',
    name: '备用服务器',
    address: '192.0.2.20',
    port: 22
  };

  await useDesktopBackend(page, {
    hosts: [remoteHost, standbyHost],
    credentials: [sshCredential],
    projects: [project],
    activeProjectId: project.id,
    offlineDir,
    offlinePackages
  });

  await openPackagesTab(page);
  const panel = packagesPanel(page);
  await panel.locator('.el-table__row').first().locator('.el-checkbox').click();
  await panel.getByRole('button', { name: '上传并导入' }).click();

  const dialog = page.getByRole('dialog', { name: '上传并导入' });
  const hostSelect = dialog.locator('.el-form-item', { hasText: '目标主机' }).locator('.el-select');
  await expect(hostSelect).toContainText('测试服务器 · 192.0.2.10');
  await hostSelect.click();
  await page.getByRole('option', { name: '备用服务器 · 192.0.2.20' }).click();
  await expect(hostSelect).toContainText('备用服务器 · 192.0.2.20');

  await dialog.getByRole('button', { name: '上传并导入' }).click();
  await expect(dialog).toBeHidden();

  const upload = await page.evaluate(() =>
    window.__deployTestCalls.find((call) => call.command === 'upload_remote_image_bundle')
  );
  expect(upload.args).toMatchObject({
    host: '192.0.2.20',
    port: 22,
    user: 'deploy'
  });
});

test('未配置远程主机时不能上传并导入', async ({ page }) => {
  await useDesktopBackend(page, {
    projects: [project],
    activeProjectId: project.id,
    offlineDir,
    offlinePackages
  });

  await openPackagesTab(page);
  const panel = packagesPanel(page);
  await panel.locator('.el-table__row').first().locator('.el-checkbox').click();

  await expect(panel.getByRole('button', { name: '上传并导入' })).toBeDisabled();
});
