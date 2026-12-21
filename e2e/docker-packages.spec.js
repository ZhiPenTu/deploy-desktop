import { expect, test } from '@playwright/test';
import { remoteHost, sshCredential, useDesktopBackend } from './support/desktop.js';

test('系统环境与离线包页面列出 Linux 版本并下载指定版本', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, { hosts: [], projects: [] });
  await page.goto('/');
  await page.locator('.nav-menu .nav-item', { hasText: '系统环境与离线包' }).click();

  await expect(page.locator('.page-title')).toHaveText('系统环境与离线包');
  const linuxTable = page.locator('.section-card', { hasText: 'Linux 一体安装包' });
  await page.getByRole('button', { name: '获取在线版本' }).click();
  await expect(linuxTable.locator('.el-table__row')).toHaveCount(2);
  await expect(linuxTable).toContainText('27.5.1');
  await expect(linuxTable).not.toContainText('24.0.9');
  await expect(linuxTable).toContainText('每个架构显示最新版本');

  await page.locator('.header-actions .el-checkbox').click();
  await expect(linuxTable.locator('.el-table__row')).toHaveCount(4);
  await expect(linuxTable).toContainText('24.0.9');
  await expect(linuxTable).toContainText('包含 Docker Engine 与 Compose');

  const row = linuxTable.locator('.el-table__row', { hasText: '27.5.1' }).first();
  await row.getByRole('button', { name: '下载', exact: true }).click();

  const progressDialog = page.locator('.el-dialog').filter({ hasText: 'Docker 27.5.1 已下载' });
  await expect(progressDialog).toBeVisible();
  await expect(progressDialog.locator('.el-progress')).toBeVisible();
  await progressDialog.getByRole('button', { name: '关闭' }).click();
  await expect(row.getByRole('button', { name: '重新下载' })).toBeVisible();

  await linuxTable.getByRole('button', { name: '打开文件位置' }).click();
  const openCall = await page.evaluate(() =>
    window.__deployTestCalls.find((item) => item.command === 'open_local_directory')
  );
  expect(openCall.args).toEqual({ path: '/tmp/downloads' });

  const call = await page.evaluate(() =>
    window.__deployTestCalls.find((item) => item.command === 'predownload_docker_bundle')
  );
  expect(call.args).toMatchObject({ arch: 'x86_64', engineVersion: '27.5.1' });
  expect(problems).toEqual([]);
});

test('已下载的离线包可通过安装弹窗选择本机或远程主机安装', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [remoteHost],
    credentials: [sshCredential],
    projects: [],
    localDockerBundles: [
      {
        arch: 'x86_64',
        label: 'AMD64（x86_64）',
        version: '29.10.2',
        composeVersion: '2.24.7',
        sizeBytes: 92 * 1024 * 1024,
        path: '/tmp/downloads/docker-bundle-x86_64-29.10.2.tgz'
      }
    ]
  });

  await page.goto('/');
  await page.locator('.nav-menu .nav-item', { hasText: '系统环境与离线包' }).click();

  const row = page.locator('.bundle-table .el-table__row', { hasText: '29.10.2' }).first();
  await expect(row.getByRole('button', { name: '安装', exact: true })).toBeVisible();
  await expect(row.getByRole('button', { name: '重新下载', exact: true })).toBeVisible();

  // 1. 选择当前机器安装
  await row.getByRole('button', { name: '安装', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: '安装 Docker 与 Compose' });
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('29.10.2');
  await dialog.getByRole('button', { name: '开始安装' }).click();

  const resultDialog = page.getByRole('dialog', { name: '安装结果' });
  await expect(resultDialog).toBeVisible();
  await expect(resultDialog).toContainText('当前机器');
  await resultDialog.getByRole('button', { name: '关闭' }).click();

  // 2. 选择远程机器安装
  await row.getByRole('button', { name: '安装', exact: true }).click();
  await expect(dialog).toBeVisible();
  await dialog.getByText('远程机器', { exact: true }).click();
  await expect(dialog).toContainText('192.0.2.10:2222');
  await dialog.getByRole('button', { name: '开始安装' }).click();

  await expect(resultDialog).toBeVisible();
  await expect(resultDialog).toContainText('deploy@192.0.2.10:2222');
  await resultDialog.getByRole('button', { name: '关闭' }).click();

  const calls = await page.evaluate(() =>
    window.__deployTestCalls
      .filter((item) => item.command === 'install_docker_engine_auto')
      .map((item) => item.args)
  );
  expect(calls).toHaveLength(2);
  expect(calls[0]).toMatchObject({ host: null, arch: 'x86_64', engineVersion: '29.10.2' });
  expect(calls[1]).toMatchObject({
    host: '192.0.2.10',
    port: 2222,
    user: 'deploy',
    keyPath: sshCredential.privateKeyPath,
    arch: 'x86_64',
    engineVersion: '29.10.2'
  });
  expect(problems).toEqual([]);
});
