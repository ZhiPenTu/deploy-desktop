import { expect, test } from '@playwright/test';
import { useDesktopBackend } from './support/desktop.js';

test('离线包页面列出多个版本并下载指定版本', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, { hosts: [], projects: [] });
  await page.goto('/');
  await page.locator('.nav-menu .nav-item', { hasText: '离线包下载' }).click();

  await expect(page.locator('.page-title')).toHaveText('离线包下载');
  const linuxTable = page.locator('.section-card', { hasText: 'Linux 一体安装包' });
  await expect(linuxTable.locator('.el-table__row')).toHaveCount(4);
  await expect(linuxTable).toContainText('27.5.1');
  await expect(linuxTable).toContainText('24.0.9');
  await expect(linuxTable).toContainText('可下载');

  const row = linuxTable.locator('.el-table__row', { hasText: '27.5.1' }).first();
  await row.getByRole('button', { name: '下载', exact: true }).click();

  await expect(linuxTable).toContainText('Docker 27.5.1 已下载');
  await expect(row.getByRole('button', { name: '重新下载' })).toBeVisible();

  const call = await page.evaluate(() =>
    window.__deployTestCalls.find((item) => item.command === 'predownload_docker_bundle')
  );
  expect(call.args).toMatchObject({ arch: 'x86_64', engineVersion: '27.5.1' });
  expect(problems).toEqual([]);
});

test('离线包页面展示 Windows 与 macOS 安装包', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [],
    projects: [],
    dockerOfflineCatalog: {
      packages: [
        {
          platform: 'linux',
          arch: 'x86_64',
          version: '29.9.3',
          build: '',
          fileName: 'docker-29.9.3.tgz',
          downloaded: false,
          sizeBytes: 0
        },
        {
          platform: 'windows',
          arch: 'amd64',
          version: '4.98.0',
          build: '245422',
          fileName: 'Docker-Desktop-4.98.0-245422-amd64.exe',
          downloaded: false,
          sizeBytes: 0
        },
        {
          platform: 'macos',
          arch: 'arm64',
          version: '4.98.0',
          build: '245422',
          fileName: 'Docker-4.98.0-245422-arm64.dmg',
          downloaded: true,
          sizeBytes: 2048
        }
      ],
      defaultPlatform: 'windows:amd64',
      downloadDir: '/tmp/downloads',
      warnings: []
    }
  });
  await page.goto('/');
  await page.locator('.nav-menu .nav-item', { hasText: '离线包下载' }).click();

  const desktopTable = page.locator('.section-card', { hasText: 'Docker Desktop' });
  await expect(desktopTable.locator('.el-table__row')).toHaveCount(2);
  await expect(desktopTable).toContainText('Docker-Desktop-4.98.0-245422-amd64.exe');
  await expect(desktopTable).toContainText('已下载');
  expect(problems).toEqual([]);
});
