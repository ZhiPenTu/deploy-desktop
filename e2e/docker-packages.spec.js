import { expect, test } from '@playwright/test';
import { useDesktopBackend } from './support/desktop.js';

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
