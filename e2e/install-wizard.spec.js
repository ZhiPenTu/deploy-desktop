import { expect, test } from '@playwright/test';
import { remoteHost, sshCredential, useDesktopBackend } from './support/desktop.js';

const localHost = {
  id: 'host-local',
  kind: 'local',
  name: '本机',
  address: '',
  port: 22,
  credentialId: '',
  notes: '自动化测试数据',
  updatedAt: 1_760_000_000_000
};

const localProject = {
  id: 'project-local',
  name: '演示项目',
  hostId: 'host-local',
  installDir: '/srv/deploy-demo',
  lastBundleDir: ''
};

const localEnv = {
  os: 'linux',
  arch: 'x86_64',
  os_release: 'Ubuntu 24.04',
  cpu_cores: 8,
  total_memory_mb: 16384,
  available_memory_mb: 8192,
  disk_available_gb: 120.5,
  docker_installed: true,
  docker_version: '27.1.1',
  docker_running: true,
  compose_installed: true,
  compose_version: '2.29.1',
  ports: [
    { port: 5173, protocol: 'TCP', service: '管理控制台', available: true, occupying_process: null }
  ],
  is_ready: true,
  issues: []
};

const offlineEnv = {
  ...localEnv,
  docker_running: false,
  compose_installed: false,
  is_ready: false,
  issues: ['Docker 服务未处于运行状态']
};

async function openWizard(page) {
  await page.goto('/');
  await page.locator('.nav-menu .nav-item', { hasText: '部署向导' }).click();
}

async function expectStepperFits(page) {
  const overflow = await page
    .locator('.stepper')
    .evaluate((element) => element.scrollWidth - element.clientWidth);
  expect(overflow).toBeLessThanOrEqual(0);
}

test('部署向导展示完整步骤条并标记当前步骤', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await openWizard(page);

  const steps = page.locator('.steps-header .stepper .step');
  await expect(steps).toHaveCount(5);
  await expect(steps).toHaveText([
    '1选择项目',
    '2检测环境',
    '3选择制品',
    '4解压制品',
    '5部署版本'
  ]);
  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('1选择项目');
  await expect(page.locator('.steps-header')).toBeVisible();
  await expectStepperFits(page);

  const empty = page.locator('.project-empty');
  await expect(empty).toContainText('当前没有可用项目');
  await expect(empty.getByRole('button', { name: '前往项目管理' })).toBeVisible();
  await expect(page.getByRole('button', { name: '下一步：检测环境' })).toBeDisabled();

  expect(problems).toEqual([]);
});

test('部署向导免密配置失败时展示并复制公钥', async ({ page }) => {
  await page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
  const project = { ...localProject, id: 'remote-access-project', hostId: remoteHost.id };
  await useDesktopBackend(page, {
    hosts: [remoteHost],
    credentials: [sshCredential],
    projects: [project],
    activeProjectId: project.id,
    remoteEnv: localEnv
  });
  await openWizard(page);

  await page.getByRole('button', { name: '配置免密登录' }).click();
  await page.locator('.el-message-box').getByRole('button', { name: '开始配置' }).click();
  const result = page.locator('.ssh-result');
  await expect(result).toContainText('ssh-ed25519');
  await result.getByRole('button', { name: '复制公钥' }).click();
  await expect(page.locator('.el-message__content').last()).toContainText('公钥已复制');
});

test('部署目标与环境检测步骤展示项目、主机与环境指标', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv
  });
  await openWizard(page);

  const target = page.locator('.step-card').first();
  await expect(target.locator('.project-select')).toContainText('演示项目');
  await expect(target).toContainText('本机');
  await expect(target.locator('.path-text')).toHaveText('/srv/deploy-demo');
  await expect(target.locator('.step-footer .field-hint')).toHaveText('部署目标：本机');

  await target.getByRole('button', { name: '下一步：检测环境' }).click();

  const environment = page.locator('.step-card').first();
  await expect(environment.locator('h3')).toHaveText('检测目标环境');
  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('2检测环境');
  await expect(environment.locator('.metric-card')).toHaveText([
    '操作系统 / 架构Ubuntu 24.04 / x86_64',
    'CPU 核心8 核',
    '物理内存16384 MB',
    '可用磁盘120.5 GB'
  ]);
  await expect(environment.locator('.status-row')).toContainText('Docker 正常运行');
  await expect(environment.locator('.status-row')).toContainText('Compose 已安装');
  await expect(environment.locator('.el-table')).toHaveCount(0);
  await expect(environment.getByRole('button', { name: '下一步：选择制品' })).toBeEnabled();

  await environment.getByRole('button', { name: '上一步' }).click();
  await expect(page.locator('.step-card').first().locator('h3')).toHaveText('确认部署目标');
  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('1选择项目');

  expect(problems).toEqual([]);
});

test('选择部署制品时默认使用项目已绑定的制品源', async ({ page }) => {
  const project = { ...localProject, sourceId: 'src-standard' };
  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [project],
    activeProjectId: project.id,
    localEnv,
    artifactSources: [
      { id: 'src-400m', name: '400m', type: 'yunxiaoFlow' },
      { id: 'src-standard', name: '标准版流水线', type: 'yunxiaoFlow' }
    ]
  });
  await openWizard(page);
  await page.getByRole('button', { name: '下一步：检测环境' }).click();
  await page.getByRole('button', { name: '下一步：选择制品' }).click();
  const sourceSelect = page.locator('.wizard-artifact-picker .el-select').first();
  await expect(sourceSelect).toContainText('标准版流水线');
  await expect(sourceSelect).not.toContainText('400m');
});

test('一键安装自动完成 Docker 与 Compose 安装并重新检测', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv: offlineEnv
  });
  await openWizard(page);
  await page.getByRole('button', { name: '下一步：检测环境' }).click();

  const environment = page.locator('.step-card').first();
  await environment.getByRole('button', { name: '一键安装', exact: true }).click();
  await page.getByRole('button', { name: '开始安装' }).click();

  await expect(environment.locator('.step-list')).toContainText('Docker 守护进程运行正常');
  await expect(environment.locator('.status-row')).toContainText('Docker 正常运行');
  await expect(environment.locator('.status-row')).toContainText('Compose 已安装');

  const call = await page.evaluate(() =>
    window.__deployTestCalls.find((item) => item.command === 'install_docker_engine_auto')
  );
  expect(call.args).toMatchObject({ host: null, port: 22 });
  expect(problems).toEqual([]);
});

const demoPreparedBundle = {
  dir: '/tmp/bundle-demo',
  version: 'v1.4.0',
  commit: 'abc1234',
  md5: '',
  sizeBytes: 2048,
  files: 12
};

const demoBundlePlan = {
  bundleDir: '/tmp/bundle-demo',
  product: 'demo',
  displayName: '演示产品',
  version: 'v1.4.0',
  buildNumber: '104',
  commit: 'abc1234',
  commitShort: 'abc1234',
  branch: 'main',
  builtAt: '2026-10-01T08:00:00Z',
  runtime: 'docker',
  compose: 'deploy/docker-compose.yml',
  variant: 'standard',
  components: [
    { key: 'web', label: 'Web 控制台', services: ['web'], artifacts: [] },
    { key: 'api', label: '接口服务', services: ['api'], artifacts: [] }
  ],
  services: [
    { key: 'web', label: 'Web 控制台', role: 'app' },
    { key: 'api', label: '接口服务', role: 'app' }
  ],
  dataVolumes: [{ name: 'demo-data', service: 'web', image: 'nginx', required: true }],
  dataPaths: [{ path: 'deploy/backups', mode: 'preserve' }],
  database: null,
  images: [
    {
      imageRef: 'demo/web:1.4.0',
      role: 'app',
      required: true,
      bundleFile: 'images/web.tar',
      source: 'compose',
      presentLocally: true
    },
    {
      imageRef: 'demo/api:1.4.0',
      role: 'app',
      required: true,
      bundleFile: '',
      source: 'compose',
      presentLocally: false
    }
  ],
  imageCheck: 'checked',
  fileCount: 12,
  totalBytes: 2048,
  steps: []
};

const demoDeploymentReview = {
  composeFile: 'deploy/docker-compose.yml',
  targetComposeFile: '/srv/deploy-demo/docker-compose.yml',
  currentCompose: 'services:\n  web:\n    image: demo/web:1.3.0\n',
  desiredCompose: 'services:\n  web:\n    image: demo/web:1.4.0\n  api:\n    image: demo/api:1.4.0\n',
  installDir: '/srv/deploy-demo',
  hasDeployment: true,
  targetChecked: true,
  imageCheck: 'checked',
  dockerRunning: true,
  composeAvailable: true,
  composeChanged: true,
  targetPlatform: 'linux/amd64',
  services: [
    {
      name: 'web',
      image: 'demo/web:1.4.0',
      currentImage: 'demo/web:1.3.0',
      containerName: 'demo-web-1',
      containerState: 'running',
      containerHealth: 'healthy',
      ports: ['8080:80'],
      dependsOn: [],
      profiles: [],
      change: 'changed'
    },
    {
      name: 'api',
      image: 'demo/api:1.4.0',
      currentImage: '',
      containerName: '',
      containerState: 'not_created',
      containerHealth: 'none',
      ports: [],
      dependsOn: ['web'],
      profiles: [],
      change: 'added'
    }
  ],
  images: [
    {
      imageRef: 'demo/web:1.4.0',
      services: ['web'],
      dockerPresent: true,
      status: 'ready',
      platform: 'linux/amd64',
      targetPlatform: 'linux/amd64',
      detail: '目标 Docker 已具备该镜像',
      pullable: false,
      localFile: 'images/web.tar'
    },
    {
      imageRef: 'demo/api:1.4.0',
      services: ['api'],
      dockerPresent: false,
      status: 'missing',
      platform: '',
      targetPlatform: 'linux/amd64',
      detail: '目标 Docker 中没有该镜像，可拉取或导入',
      pullable: true,
      localFile: ''
    }
  ],
  ports: [
    {
      port: 8080,
      protocol: 'tcp',
      service: 'web',
      available: true,
      owned: false,
      status: 'free',
      occupant: ''
    }
  ],
  artifacts: [
    {
      key: 'compose',
      label: '编排文件',
      source: 'deploy/docker-compose.yml',
      root: 'deploy',
      path: 'docker-compose.yml',
      target: '/srv/deploy-demo/deploy/docker-compose.yml',
      kind: 'file',
      status: 'present',
      expectedBytes: 128,
      actualBytes: 128,
      expectedFiles: 1,
      actualFiles: 1
    }
  ],
  artifactIssues: [],
  missingImages: ['demo/api:1.4.0'],
  unreadyImages: ['demo/api:1.4.0'],
  issues: [],
  warnings: [],
  ready: false,
  canFirstDeploy: false,
  canIncrementalUpdate: false
};

async function openReviewStep(page) {
  await openWizard(page);
  await page.getByRole('button', { name: '下一步：检测环境' }).click();
  await page.getByRole('button', { name: '下一步：选择制品' }).click();
  await page.getByRole('button', { name: '选择已解压目录' }).click();
  await expect(page.locator('.selection-summary')).toContainText('已选择：bundle-demo');
  await page.getByRole('button', { name: '下一步：解压制品' }).click();
  await page.getByRole('button', { name: '校验交付包' }).click();
  await expect(page.locator('.prepare-panel .el-alert')).toContainText('交付包已准备就绪');
  await page.getByRole('button', { name: '下一步：核对并部署' }).click();
  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('5部署版本');
  await expect(page.locator('.review-summary strong')).toHaveText(
    /可以开始部署|需要先处理阻断项|核对未完成/
  );
  const expandReview = page.getByRole('button', { name: '展开详情' });
  if (await expandReview.isVisible()) await expandReview.click();
}

const wizardOfflinePackages = [
  {
    name: 'api.tar',
    sizeBytes: 4096,
    modifiedMs: 1_760_000_000_000,
    imageRefs: ['demo/api:1.4.0']
  },
  {
    name: 'web.tar',
    sizeBytes: 2048,
    modifiedMs: 1_760_000_000_000,
    imageRefs: ['demo/web:1.4.0']
  }
];

async function setupOfflineImageImport(page, options = {}) {
  const project = { ...localProject, id: 'remote-offline-project', hostId: remoteHost.id };
  const apiReference = options.digest
    ? `demo/api:1.4.0@sha256:${'a'.repeat(64)}`
    : 'demo/api:1.4.0';
  const initialReview = {
    ...demoDeploymentReview,
    ready: false,
    canIncrementalUpdate: false,
    images: demoDeploymentReview.images.map((image) => {
      if (image.imageRef === 'demo/api:1.4.0') return { ...image, imageRef: apiReference };
      if (image.imageRef === 'demo/web:1.4.0') {
        return {
          ...image,
          status: 'platform_mismatch',
          platform: 'linux/arm64',
          detail: '现有镜像为 linux/arm64，目标为 linux/amd64',
          pullable: true
        };
      }
      return image;
    })
  };
  const readyReview = {
    ...demoDeploymentReview,
    ready: true,
    canIncrementalUpdate: true,
    missingImages: [],
    unreadyImages: [],
    images: demoDeploymentReview.images.map((image) =>
      image.imageRef === 'demo/api:1.4.0'
        ? {
            ...image,
            imageRef: apiReference,
            dockerPresent: true,
            status: 'ready',
            platform: 'linux/amd64',
            detail: '目标 Docker 已具备该镜像',
            pullable: false,
            localFile: 'api.tar'
          }
        : image)
  };
  await useDesktopBackend(page, {
    hosts: [remoteHost],
    credentials: [sshCredential],
    projects: [project],
    activeProjectId: project.id,
    localEnv,
    remoteEnv: localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentReview: initialReview,
    offlineDir: '/offline',
    offlinePackages: wizardOfflinePackages,
    dockerImages: options.dockerImages || []
  });
  await page.addInitScript(({ readyReview }) => {
    const original = window.__TAURI_INTERNALS__.invoke;
    let imported = false;
    window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
      if (command === 'import_remote_image_bundle') {
        window.__deployTestCalls.push({ command, args });
        imported = true;
        return ['Loaded image'];
      }
      if (command === 'inspect_deployment_review' && imported) {
        return structuredClone(readyReview);
      }
      return original(command, args);
    };
  }, { readyReview });
  await openReviewStep(page);
  await page.getByRole('tab', { name: '镜像与修复' }).click();
}

test('部署核对页展示本机离线包，勾选后上传并导入', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));
  page.on('console', (message) => {
    if (['error', 'warning'].includes(message.type())) problems.push(message.text());
  });

  await setupOfflineImageImport(page);

  await expect(page.getByRole('radio', { name: '从镜像仓库拉取' })).toHaveCount(0);
  await expect(page.getByRole('radio', { name: '本机拉取后传入' })).toHaveCount(0);
  await expect(page.getByRole('button', { name: '选择目录' })).toHaveCount(0);

  const preparation = page.locator('.image-preparation');
  await expect(preparation).toContainText('从离线镜像包准备');
  await expect(preparation).toContainText('api.tar');
  await expect(preparation).toContainText('web.tar');
  await expect(preparation).toContainText('离线包目录：/offline');
  await expect(preparation).toContainText('手动拉取');
  await expect(preparation.locator('pre')).toContainText('docker pull --platform linux/amd64 demo/api:1.4.0');
  await expect(page.getByRole('button', { name: '开始完整版本部署' })).toBeDisabled();

  const apiRow = preparation.locator('.el-table__row', { hasText: 'api.tar' });
  await apiRow.locator('.el-checkbox').click();
  await expect(preparation).toContainText('已选择 1 个离线包');
  await preparation.getByRole('button', { name: '上传并导入' }).click();

  await expect(
    page.getByText('已上传并导入 1 个离线包，目标镜像核对通过。', { exact: true })
  ).toBeVisible();
  await expect(page.getByRole('button', { name: '开始完整版本部署' })).toBeEnabled();

  const calls = await page.evaluate(() => window.__deployTestCalls);
  const upload = calls.find((item) => item.command === 'upload_remote_image_bundle');
  expect(upload.args).toMatchObject({
    host: remoteHost.address,
    port: remoteHost.port,
    user: sshCredential.username,
    localDir: '/offline',
    remoteBundleDir: '/srv/deploy-demo/bundle',
    files: ['api.tar'],
    overwrite: true
  });
  const imported = calls.find((item) => item.command === 'import_remote_image_bundle');
  expect(imported.args).toMatchObject({
    remoteBundleDir: '/srv/deploy-demo/bundle',
    files: ['api.tar']
  });
  const removed = calls.find((item) => item.command === 'remove_remote_image_files');
  expect(removed.args).toMatchObject({
    remoteBundleDir: '/srv/deploy-demo/bundle',
    files: ['api.tar']
  });
  expect(problems).toEqual([]);
});

test('部署核对页可从本机镜像勾选上传并导入', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));
  page.on('console', (message) => {
    if (['error', 'warning'].includes(message.type())) problems.push(message.text());
  });

  await setupOfflineImageImport(page, {
    dockerImages: [
      {
        reference: 'demo/api:1.4.0',
        repository: 'demo/api',
        tag: '1.4.0',
        id: `sha256:${'a'.repeat(64)}`,
        digest: '',
        sizeBytes: 4096,
        sizeText: '4.0 KB',
        architecture: 'linux/amd64',
        createdText: '3 天前',
        exportable: true
      },
      {
        reference: 'demo/web:1.4.0',
        repository: 'demo/web',
        tag: '1.4.0',
        id: `sha256:${'b'.repeat(64)}`,
        digest: '',
        sizeBytes: 2048,
        sizeText: '2.0 KB',
        architecture: 'linux/amd64',
        createdText: '3 天前',
        exportable: true
      }
    ]
  });

  const local = page.locator('.local-preparation');
  await expect(local).toContainText('从本机镜像准备');
  await expect(local).toContainText('demo/api:1.4.0');
  await expect(local).toContainText('linux/amd64');
  await expect(local).toContainText('可用');

  const apiRow = local.locator('.el-table__row', { hasText: 'demo/api:1.4.0' });
  await apiRow.locator('.el-checkbox').click();
  await expect(local).toContainText('已选择 1 个本机镜像');
  await local.getByRole('button', { name: '上传并导入' }).click();

  await expect(
    page.getByText('已从本机镜像导出并导入 1 个，目标镜像核对通过。', { exact: true })
  ).toBeVisible();
  await expect(page.getByRole('button', { name: '开始完整版本部署' })).toBeEnabled();

  const calls = await page.evaluate(() => window.__deployTestCalls);
  const exported = calls.find((item) => item.command === 'export_local_docker_images');
  expect(exported.args.references).toEqual(['demo/api:1.4.0']);
  const upload = calls.find((item) => item.command === 'upload_remote_image_bundle');
  expect(upload.args).toMatchObject({
    localDir: '/offline',
    remoteBundleDir: '/srv/deploy-demo/bundle',
    files: ['demo_api_1.4.0.tar'],
    overwrite: true
  });
  const imported = calls.find((item) => item.command === 'import_remote_image_bundle');
  expect(imported.args).toMatchObject({
    remoteBundleDir: '/srv/deploy-demo/bundle',
    files: ['demo_api_1.4.0.tar']
  });
  expect(problems).toEqual([]);
});

test('固定摘要的手动拉取去掉摘要并按标签拉取', async ({ page }) => {
  await setupOfflineImageImport(page, { digest: true });
  const preparation = page.locator('.image-preparation');
  await expect(preparation.locator('pre')).toContainText(
    'docker pull --platform linux/amd64 demo/api:1.4.0'
  );
  await expect(preparation.locator('pre')).not.toContainText('sha256:');
  await expect(preparation).toContainText('需要重新生成制品');
});

test('部署核对页保留手动拉取指令', async ({ page }) => {
  await setupOfflineImageImport(page);
  const preparation = page.locator('.image-preparation');
  await expect(preparation).toContainText('手动拉取');
  await expect(preparation).toContainText('复制指令');
  await expect(preparation.locator('pre')).toContainText('docker pull --platform linux/amd64 demo/api:1.4.0');
  await expect(preparation.locator('pre')).toContainText(
    'docker pull --platform linux/amd64 demo/web:1.4.0'
  );
  await preparation.getByRole('button', { name: '打开终端' }).click();
  const terminal = await page.evaluate(() =>
    window.__deployTestCalls.find((item) => item.command === 'open_ssh_terminal')
  );
  expect(terminal.args).toMatchObject({
    host: remoteHost.address,
    port: remoteHost.port,
    user: sshCredential.username
  });
});

test('Compose 项目切换需要显式确认并说明数据卷影响', async ({ page }, testInfo) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));
  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentReview: {
      ...demoDeploymentReview,
      issues: [],
      warnings: [],
      ready: true,
      projectName: 'tt-net-manager',
      currentProjectName: 'tt-net-manager-lowmem',
      projectChanged: true,
      missingImages: [],
      unreadyImages: [],
      images: demoDeploymentReview.images.map((image) => ({
        ...image,
        status: 'ready',
        platform: 'linux/amd64'
      }))
    }
  });
  await openReviewStep(page);
  const review = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) });
  await expect(review.locator('.el-alert--warning')).toContainText(
    '本次部署会切换 Compose 项目：tt-net-manager-lowmem -> tt-net-manager'
  );
  await expect(review.locator('.el-alert--warning')).toContainText('旧项目数据卷会保留');
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
      if (command === 'deploy_local_version') {
        if (args.dryRun) {
          return {
            success: true,
            recovered: false,
            recoveryFailed: false,
            stage: 'preparing',
            version: 'v1.4.0',
            previousVersion: 'v1.3.0',
            projectChanged: true,
            projectName: 'tt-net-manager',
            previousProjectName: 'tt-net-manager-lowmem',
            preservedVolumes: ['tt-net-manager-lowmem_mysql-data'],
            transactionId: '',
            snapshotDir: '',
            error: null,
            output: '预检通过：检测到 Compose 项目切换',
            durationSecs: 1,
            status: null
          };
        }
        window.__switchDeployArgs = args;
        return {
          success: true,
          recovered: false,
          recoveryFailed: false,
          previousVersion: 'v1.3.0',
          transactionId: 'txn-switch',
          snapshotDir: '/srv/deploy-demo/.deploy-desktop/transactions/txn-switch/snapshot',
          error: null,
          output: '部署完成',
          status: { id: 'txn-switch', state: 'committed', hadDeployment: true, deploymentStarted: true }
        };
      }
      if (command === 'inspect_deployment_review') {
        return {
          ready: true,
          targetChecked: true,
          artifacts: [],
          services: [{ name: 'web', containerState: 'running', containerHealth: 'healthy' }],
          images: [],
          checkedAt: new Date().toISOString()
        };
      }
      return invoke(command, args);
    };
  });
  const step = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '部署完整版本' }) });
  await step.getByRole('button', { name: '开始完整版本部署' }).click();
  const dialog = page.getByRole('dialog', { name: '确认切换版本并部署' });
  await expect(dialog).toContainText('tt-net-manager-lowmem');
  await expect(dialog).toContainText('旧项目数据卷会保留');
  await page.screenshot({
    path: testInfo.outputPath('project-switch-confirm.png'),
    fullPage: true,
    animations: 'disabled'
  });
  await dialog.getByRole('button', { name: '确认切换并部署' }).click();
  await expect(page.locator('.el-dialog').filter({ hasText: '完整版本部署完成' })).toBeVisible();
  expect(await page.evaluate(() => window.__switchDeployArgs?.allowProjectSwitch)).toBe(true);
  expect(problems).toEqual([]);
});

test('部署版本页展示服务、镜像与配置差异', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentReview: demoDeploymentReview
  });

  await openReviewStep(page);

  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('5部署版本');
  const review = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) });
  await expect(review).toHaveCount(1);
  await expect(review.locator('.status-row')).toContainText('检测到现有部署');
  await expect(review.locator('.status-row')).toContainText('制品版本 v1.4.0');
  await expect(review.locator('.status-row')).toContainText('2 个服务');
  await expect(review.locator('.compose-review-heading')).toContainText(
    '部署清单：deploy/docker-compose.yml'
  );
  await expect(review.getByText('配置有变化', { exact: false })).toBeVisible();

  // 只统计当前标签页的表格行，未激活的标签页仍留在 DOM 中。
  const activeRows = () => review.getByRole('tabpanel').locator('.el-table__row');
  await review.getByRole('tab', { name: '服务清单比对' }).click();
  await expect(activeRows()).toHaveCount(2);
  await expect(activeRows().nth(0)).toContainText('web');
  await expect(activeRows().nth(0)).toContainText('demo/web:1.4.0');
  await expect(activeRows().nth(0)).toContainText('demo/web:1.3.0');
  await expect(activeRows().nth(0)).toContainText('有变化');
  await expect(activeRows().nth(0)).toContainText('运行中');
  await expect(activeRows().nth(1)).toContainText('新增');
  await expect(activeRows().nth(1)).toContainText('未创建');

  await review.getByRole('tab', { name: '制品文件' }).click();
  await expect(activeRows()).toHaveCount(1);
  await expect(activeRows().nth(0)).toContainText('编排文件');
  await expect(activeRows().nth(0)).toContainText('已存在');

  await review.getByRole('tab', { name: '镜像与修复' }).click();
  await expect(activeRows().nth(0)).toContainText('demo/web:1.4.0');
  await expect(activeRows().nth(0)).toContainText('已就绪');
  await expect(activeRows().nth(1)).toContainText('demo/api:1.4.0');
  await expect(activeRows().nth(1)).toContainText('缺失');
  await expect(activeRows().nth(1)).toContainText('目标 Docker 中没有该镜像');

  await expect(review.locator('.image-preparation')).toContainText('从离线镜像包准备');
  await expect(review.locator('.image-preparation')).toContainText('离线包目录中没有文件');
  await expect(review.getByRole('button', { name: '上传并导入' })).toBeDisabled();
  await expect(page.getByRole('button', { name: '开始完整版本部署' })).toBeDisabled();
  await expect(page.locator('.review-summary')).toContainText('需要先处理阻断项');

  await review.getByRole('tab', { name: '端口检查' }).click();
  await expect(activeRows()).toHaveCount(1);
  await expect(activeRows().nth(0)).toContainText('8080');
  await expect(activeRows().nth(0)).toContainText('web');
  await expect(activeRows().nth(0)).toContainText('空闲');

  await review.getByRole('button', { name: '查看配置对比' }).click();
  const dialog = page.locator('.config-diff-dialog');
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText('部署配置对比');
  await expect(dialog.locator('.diff-summary')).toContainText('差异');
  await dialog.getByRole('button', { name: '关闭' }).click();
  await expect(dialog).toBeHidden();

  await page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '部署完整版本' }) })
    .getByRole('button', { name: '上一步' })
    .click();
  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('4解压制品');
  await expect(page.locator('.step-card').first().locator('h3')).toHaveText('解压并校验制品');

  expect(problems).toEqual([]);
});

test('部署版本页在镜像齐全时显示就绪状态并允许部署', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentReview: {
      ...demoDeploymentReview,
      composeChanged: false,
      missingImages: [],
      unreadyImages: [],
      ready: true,
      canIncrementalUpdate: true,
      issues: [],
      warnings: [],
      images: demoDeploymentReview.images.map((item) => ({
        ...item,
        status: 'ready',
        platform: 'linux/amd64',
        detail: '目标 Docker 已具备该镜像',
        pullable: false
      })),
      services: demoDeploymentReview.services.map((item) => ({
        ...item,
        change: 'unchanged',
        currentImage: item.image
      }))
    }
  });

  await openReviewStep(page);

  const review = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) });
  await expect(review.locator('.status-row')).toContainText('2 个服务');
  await expect(review.getByText('配置有变化', { exact: false })).toBeHidden();
  await expect(review.locator('.image-preparation')).toContainText('镜像已就绪');
  await expect(page.getByRole('button', { name: '开始完整版本部署' })).toBeEnabled();
  await review.getByRole('tab', { name: '服务清单比对' }).click();
  const serviceRows = review.getByRole('tabpanel').locator('.el-table__row');
  await expect(serviceRows).toHaveCount(2);
  await expect(serviceRows.nth(0)).toContainText('一致');
  await expect(serviceRows.nth(1)).toContainText('一致');

  expect(problems).toEqual([]);
});

test('制品文件缺失或路径异常时提供写入入口', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));
  page.on('console', (message) => {
    if (['error', 'warning'].includes(message.type())) problems.push(message.text());
  });

  const missingReview = {
    ...demoDeploymentReview,
    ready: true,
    canIncrementalUpdate: true,
    missingImages: [],
    unreadyImages: [],
    issues: [],
    warnings: [],
    images: demoDeploymentReview.images.map((item) => ({
      ...item,
      status: 'ready',
      platform: 'linux/amd64',
      detail: '目标 Docker 已具备该镜像',
      pullable: false
    })),
    artifacts: [
      {
        ...demoDeploymentReview.artifacts[0],
        status: 'missing',
        actualBytes: 0,
        actualFiles: 0
      }
    ],
    artifactIssues: ['目标部署缺少 1 个制品文件，下一步完整版本部署会写入交付包声明的全部制品。']
  };
  const repairPlan = {
    ...demoBundlePlan,
    components: [{
      key: 'config', label: '部署配置', services: [], artifacts: [{ key: 'compose' }]
    }]
  };
  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: repairPlan,
    deploymentReview: missingReview
  });
  await openReviewStep(page);
  await page.getByRole('tab', { name: '制品文件' }).click();
  await expect(page.getByRole('tabpanel').locator('.el-table__row').first()).toContainText('缺失');
  const writeButton = page.getByRole('button', { name: '下一步：部署完整版本' });
  await expect(writeButton).toBeEnabled();
  await writeButton.click();
  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('5部署版本');
  await expect(page.locator('.step-card').filter({
    has: page.getByRole('heading', { name: '核对目标环境' })
  })).toHaveCount(0);
  await expect(page.getByRole('button', { name: '开始完整版本部署' })).toBeEnabled();
  await expect(page.locator('.deployment-actions')).toHaveCount(0);
  await expect(page.getByRole('checkbox')).toHaveCount(0);
  await expect(page.getByText('部署失败时会停止新版本', { exact: false })).toBeVisible();

  const invalidReview = {
    ...missingReview,
    artifacts: [{ ...missingReview.artifacts[0], status: 'invalid' }],
    artifactIssues: ['有 1 个制品路径与交付包声明的类型不一致或包含符号链接，部署时会整体替换；目标为非空目录或符号链接时仍会停止写入。'],
    issues: []
  };
  await page.evaluate((review) => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
      if (command === 'inspect_deployment_review') {
        window.__deployTestCalls.push({ command, args });
        return structuredClone(review);
      }
      return invoke(command, args);
    };
  }, invalidReview);
  await page.getByRole('button', { name: '展开详情' }).click();
  await page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) })
    .getByRole('button', { name: '重新检查', exact: true })
    .first()
    .click();
  await page.getByRole('tab', { name: '制品文件' }).click();
  await expect(page.getByRole('tabpanel').locator('.el-table__row').first()).toContainText('路径异常');
  const review = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) });
  await expect(review.locator('.status-row')).toContainText('制品 1 项待处理');
  await expect(page.locator('.review-summary')).toContainText('可以开始部署');
  const replaceButton = review.getByRole('button', { name: '下一步：部署完整版本' });
  await expect(replaceButton).toBeEnabled();
  await replaceButton.click();
  await expect(page.getByRole('button', { name: '开始完整版本部署' })).toBeEnabled();
  expect(problems).toEqual([]);
});

test('部署版本步骤展示完整部署范围与恢复说明', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentReview: {
      ...demoDeploymentReview,
      issues: [],
      warnings: [],
      ready: true,
      canIncrementalUpdate: true,
      missingImages: [],
      unreadyImages: [],
      images: demoDeploymentReview.images.map((item) => ({
        ...item,
        status: 'ready',
        platform: 'linux/amd64',
        detail: '目标 Docker 已具备该镜像',
        pullable: false
      }))
    }
  });

  await openReviewStep(page);

  const review = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) });

  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('5部署版本');
  const step = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '部署完整版本' }) });
  const executeDesc = step.locator('.execute-section .desc');
  await expect(executeDesc).toContainText('部署目录 /srv/deploy-demo');
  await expect(executeDesc).toContainText('制品版本 v1.4.0');
  await expect(executeDesc).toContainText('全部服务');

  await expect(step.locator('.summary-item').filter({ hasText: '部署方式' })).toContainText('完整版本部署');
  await expect(step.locator('.summary-item').filter({ hasText: '失败处理' })).toContainText('自动恢复上一版本');
  await expect(step.getByText('Web 控制台', { exact: true })).toBeVisible();
  await expect(step.getByText('接口服务', { exact: true })).toBeVisible();
  await expect(step.getByText('demo-data', { exact: true })).toBeVisible();
  await expect(step.getByText('deploy/backups', { exact: true })).toBeVisible();
  await expect(step.getByRole('checkbox')).toHaveCount(0);
  await expect(step.getByText('更新前备份')).toHaveCount(0);

  await expect(step.getByRole('button', { name: '执行预检' })).toHaveCount(0);
  await expect(step.getByRole('button', { name: '开始完整版本部署' })).toBeEnabled();
  await expect(step.getByRole('button', { name: '查看集群监控' })).toHaveCount(0);

  await step.getByRole('button', { name: '上一步' }).click();
  await expect(page.locator('.stepper [aria-current="step"]')).toHaveText('4解压制品');

  expect(problems).toEqual([]);
});

test('未完成事务阻止新部署，恢复失败时要求人工处理', async ({ page }, testInfo) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));
  const failedTransaction = {
    id: 'txn-1',
    state: 'failed',
    phase: 'starting',
    error: '新版本服务未就绪',
    snapshotDir: '/srv/deploy-demo/.deploy-desktop/transactions/txn-1',
    failureStage: 'starting',
    previousVersion: 'v1.3.0',
    version: 'v1.4.0'
  };
  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentTransaction: failedTransaction,
    deploymentReview: {
      ...demoDeploymentReview,
      issues: [],
      warnings: [],
      ready: true,
      canIncrementalUpdate: true,
      missingImages: [],
      unreadyImages: [],
      images: demoDeploymentReview.images.map((item) => ({
        ...item,
        status: 'ready',
        platform: 'linux/amd64',
        detail: '目标 Docker 已具备该镜像',
        pullable: false
      }))
    }
  });

  await openReviewStep(page);
  const step = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '部署完整版本' }) });
  await expect(step.locator('.el-alert--error')).toContainText('未完成的部署事务');
  await expect(step.getByRole('button', { name: '开始完整版本部署' })).toHaveCount(0);
  await expect(step.getByRole('button', { name: '恢复上一版本' }).first()).toBeEnabled();

  await page.evaluate((transaction) => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
      if (command === 'inspect_deployment_transaction') {
        return { transaction: { ...transaction, state: 'recovery_failed', phase: 'recovery_failed', recoveryError: '数据卷恢复失败' } };
      }
      return invoke(command, args);
    };
  }, failedTransaction);
  await step.getByRole('button', { name: '上一步' }).click();
  await page.getByRole('button', { name: '下一步：核对并部署' }).click();
  const blocked = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '部署完整版本' }) });
  await expect(blocked.locator('.el-alert--error').first()).toContainText('自动恢复未完成');
  await expect(blocked.getByRole('button', { name: '恢复上一版本' })).toHaveCount(0);
  await expect(blocked).toContainText('请联系工程师完成人工恢复');
  await expect(blocked.getByText('demo-data', { exact: true })).toBeVisible();
  await page.locator('main.content-panel').evaluate((element) => element.scrollTo(0, 0));
  await page.screenshot({ path: testInfo.outputPath('manual-recovery.png'), fullPage: true, animations: 'disabled' });
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
      if (command === 'inspect_deployment_transaction') throw new Error('部署事务记录格式无效');
      return invoke(command, args);
    };
  });
  await blocked.getByRole('button', { name: '上一步' }).click();
  await page.getByRole('button', { name: '下一步：核对并部署' }).click();
  await expect(step.getByRole('button', { name: '开始完整版本部署' })).toBeDisabled();
  await expect(step.locator('.el-alert--error')).toContainText('读取部署事务失败');
  expect(problems).toEqual([]);
});

test('新版本失败并恢复上一版本时显示恢复结果与事务快照', async ({ page }, testInfo) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));
  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentReview: {
      ...demoDeploymentReview,
      ready: true,
      canIncrementalUpdate: true,
      missingImages: [],
      unreadyImages: [],
      images: demoDeploymentReview.images.map((item) => ({
        ...item,
        status: 'ready',
        platform: 'linux/amd64',
        detail: '目标 Docker 已具备该镜像',
        pullable: false
      }))
    }
  });
  await openReviewStep(page);
  const review = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) });
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
      if (command === 'deploy_local_version' && !args.dryRun) {
        return {
          success: false,
          recovered: true,
          recoveryFailed: false,
          stage: 'starting',
          version: 'v1.4.0',
          previousVersion: 'v1.3.0',
          transactionId: 'txn-recovered',
          snapshotDir: '/srv/deploy-demo/.deploy-desktop/transactions/txn-recovered',
          error: '新版本服务未就绪',
          output: '新版本部署失败，已恢复上一版本 v1.3.0',
          durationSecs: 42,
          status: null
        };
      }
      return invoke(command, args);
    };
  });
  const step = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '部署完整版本' }) });
  await step.getByRole('button', { name: '开始完整版本部署' }).click();
  await expect(page.getByRole('dialog', { name: '确认完整版本部署' })).toContainText('demo-data');
  await page.getByRole('dialog', { name: '确认完整版本部署' })
    .getByRole('button', { name: '开始部署' }).click();
  const resultDialog = page.locator('.el-dialog').filter({ hasText: '新版本部署失败，已恢复上一版本' });
  await expect(resultDialog).toBeVisible();
  await expect(resultDialog).toContainText('v1.3.0');
  await expect(resultDialog.getByText('事务快照：', { exact: false })).toContainText('txn-recovered');
  await expect(page.getByRole('dialog', { name: '确认完整版本部署' })).toBeHidden();
  await page.locator('main.content-panel').evaluate((element) => element.scrollTo(0, 0));
  await page.screenshot({ path: testInfo.outputPath('recovered-version.png'), fullPage: true, animations: 'disabled' });
  expect(problems).toEqual([]);
});

test('旧版本无法启动时说明数据已恢复但服务未启动', async ({ page }) => {
  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    dialogPath: demoPreparedBundle.dir,
    preparedBundle: demoPreparedBundle,
    bundlePlan: demoBundlePlan,
    deploymentReview: {
      ...demoDeploymentReview,
      ready: true,
      canIncrementalUpdate: true,
      missingImages: [],
      unreadyImages: [],
      images: demoDeploymentReview.images.map((item) => ({
        ...item,
        status: 'ready',
        platform: 'linux/amd64',
        detail: '目标 Docker 已具备该镜像',
        pullable: false
      }))
    }
  });
  await openReviewStep(page);
  const review = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '核对目标环境' }) });
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
      if (command === 'deploy_local_version' && !args.dryRun) {
        return {
          success: false,
          recovered: false,
          recoveryFailed: false,
          stage: 'starting',
          version: 'v1.4.0',
          previousVersion: 'v1.3.0',
          transactionId: 'txn-degraded',
          snapshotDir: '/srv/deploy-demo/.deploy-desktop/transactions/txn-degraded',
          error: '新版本服务未就绪',
          output: '已恢复部署文件与数据库数据，但未能自动启动上一版本',
          durationSecs: 42,
          status: { hadDeployment: true, deploymentStarted: true, state: 'recovered' }
        };
      }
      return invoke(command, args);
    };
  });
  const step = page
    .locator('.step-card')
    .filter({ has: page.getByRole('heading', { name: '部署完整版本' }) });
  await step.getByRole('button', { name: '开始完整版本部署' }).click();
  await page.getByRole('dialog', { name: '确认完整版本部署' })
    .getByRole('button', { name: '开始部署' }).click();
  await expect(
    page.locator('.el-dialog').filter({ hasText: '已恢复部署文件与数据库数据，但未能自动启动上一版本' })
  ).toBeVisible();
});

for (const scenario of [
  { name: '成功', success: true, recoveryFailed: false, state: 'committed', started: true, title: '完整版本部署完成' },
  { name: '自动恢复失败', success: false, recoveryFailed: true, state: 'recovery_failed', started: true, title: '新版本失败，自动恢复未完成' },
  { name: '停服前停止', success: false, recoveryFailed: false, state: 'failed', started: false, title: '部署未完成' }
]) {
  test(`完整版本部署结果：${scenario.name}`, async ({ page }) => {
    await useDesktopBackend(page, {
      hosts: [localHost],
      projects: [localProject],
      activeProjectId: localProject.id,
      localEnv,
      dialogPath: demoPreparedBundle.dir,
      preparedBundle: demoPreparedBundle,
      bundlePlan: demoBundlePlan,
      deploymentReview: {
        ...demoDeploymentReview,
        issues: [],
        warnings: [],
        ready: true,
        missingImages: [],
        unreadyImages: [],
        images: demoDeploymentReview.images.map((image) => ({ ...image, status: 'ready', platform: 'linux/amd64' }))
      }
    });
    await openReviewStep(page);
    await page.evaluate((item) => {
      const invoke = window.__TAURI_INTERNALS__.invoke;
      window.__TAURI_INTERNALS__.invoke = async (command, args = {}) => {
        if (command === 'deploy_local_version' && !args.dryRun) {
          return {
            success: item.success,
            recovered: false,
            recoveryFailed: item.recoveryFailed,
            previousVersion: 'v1.3.0',
            transactionId: 'txn-result',
            snapshotDir: '/srv/deploy-demo/.deploy-desktop/transactions/txn-result/snapshot',
            error: item.success ? null : '部署阶段失败，详情见日志',
            output: item.success ? '部署完成' : '诊断详情',
            status: { id: 'txn-result', state: item.state, hadDeployment: true, deploymentStarted: item.started }
          };
        }
        if (command === 'inspect_deployment_review') {
          return {
            ready: true,
            targetChecked: true,
            artifacts: [],
            services: item.success ? [{ name: 'web', containerState: 'running', containerHealth: 'healthy' }] : [],
            images: [],
            checkedAt: new Date().toISOString()
          };
        }
        return invoke(command, args);
      };
    }, scenario);
    const step = page.locator('.step-card').filter({ has: page.getByRole('heading', { name: '部署完整版本' }) });
    await step.getByRole('button', { name: '开始完整版本部署' }).click();
    await page.getByRole('dialog', { name: '确认完整版本部署' }).getByRole('button', { name: '开始部署' }).click();
    const resultDialog = page.locator('.el-dialog').filter({ hasText: scenario.title });
    await expect(resultDialog).toBeVisible();
    if (scenario.success) {
      await expect(resultDialog.getByRole('button', { name: '查看集群监控' })).toBeVisible();
      await resultDialog.getByRole('button', { name: '关闭' }).click();
      await expect(step.getByRole('button', { name: '开始完整版本部署' })).toBeDisabled();
    } else if (scenario.recoveryFailed) {
      await expect(resultDialog).toContainText('请联系工程师完成人工恢复');
      await expect(resultDialog.getByRole('button', { name: '恢复上一版本' })).toHaveCount(0);
    } else {
      await expect(resultDialog).toContainText('修改目标前停止');
      await expect(resultDialog.getByRole('button', { name: '恢复上一版本' }).first()).toBeVisible();
    }
  });
}

test('从制品中心选定的原包在部署向导解压步骤才解压并校验', async ({ page }) => {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`未捕获异常：${error.message}`));

  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    artifactSources: [
      {
        id: 'src-1',
        name: '生产交付流水线',
        type: 'yunxiaoFlow',
        orgId: 'org-1',
        pipelineId: 1001,
        artifactName: 'deploy-bundle',
        lastVersion: 'v1.4.0',
        lastBundleDir: '',
        lastBundleArchive: '/bundles/src-1/v1.4.0.tgz'
      }
    ],
    artifactReleases: [{
      version: 'v1.4.0',
      localArchive: '/bundles/src-1/v1.4.0.tgz'
    }],
    openedBundle: demoPreparedBundle,
    preparedBundle: demoPreparedBundle
  });

  await page.goto('/');
  await page.locator('.nav-menu .nav-item', { hasText: '制品与离线包' }).click();
  await page.locator('.source-card').getByRole('button', { name: '查看制品' }).click();
  await page.locator('.versions-card').getByRole('button', { name: '详情', exact: true }).click();
  await page.getByRole('dialog').getByRole('button', { name: '部署', exact: true }).click();
  await page.getByRole('button', { name: '下一步：检测环境' }).click();
  await page.getByRole('button', { name: '下一步：选择制品' }).click();

  await expect(page.getByRole('button', { name: /使用已下载包/ })).toBeEnabled();
  await expect(page.locator('.selection-summary')).toContainText('已选择：生产交付流水线（v1.4.0）');
  await expect(page.locator('.selection-summary')).toContainText('/bundles/src-1/v1.4.0.tgz');
  await expect(page.locator('.selection-summary')).toContainText('解压并校验');

  await page.getByRole('button', { name: '下一步：解压制品' }).click();
  const commandsBefore = await page.evaluate(() => window.__deployTestCalls.map((item) => item.command));
  expect(commandsBefore).not.toContain('open_artifact_bundle_version');
  await page.getByRole('button', { name: '解压并校验' }).click();
  await expect(page.locator('.prepare-panel .el-alert')).toContainText('交付包已准备就绪');

  const calls = await page.evaluate(() => window.__deployTestCalls);
  expect(calls.filter(({ command }) => command === 'open_artifact_bundle_version')).toEqual([
    { command: 'open_artifact_bundle_version', args: { id: 'src-1', version: 'v1.4.0' } }
  ]);
  expect(calls.map(({ command }) => command)).not.toContain('download_artifact');

  expect(problems).toEqual([]);
});

test('向导下载成功后解压失败时复用原包', async ({ page }) => {
  const version = 'v1.4.0';
  await useDesktopBackend(page, {
    hosts: [localHost],
    projects: [localProject],
    activeProjectId: localProject.id,
    localEnv,
    artifactSources: [{ id: 'src-1', name: '生产交付流水线', type: 'yunxiaoFlow' }],
    artifactReleases: [{ version, downloadUrl: 'https://example.aliyuncs.com/bundle.tgz' }],
    artifactDownload: { version, archive: `/bundles/src-1/${version}.tgz` },
    openedBundle: demoPreparedBundle
  });
  await page.goto('/');
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke;
    let firstAttempt = true;
    window.__TAURI_INTERNALS__.invoke = async (command, args, options) => {
      if (command === 'open_artifact_bundle_version' && firstAttempt) {
        firstAttempt = false;
        throw '本机磁盘空间不足';
      }
      return invoke(command, args, options);
    };
  });
  await page.locator('.nav-menu .nav-item', { hasText: '部署向导' }).click();
  await page.getByRole('button', { name: '下一步：检测环境' }).click();
  await page.getByRole('button', { name: '下一步：选择制品' }).click();
  await page.getByRole('button', { name: '选择版本', exact: true }).click();
  await page.getByRole('button', { name: '下载此版本' }).click();
  await page.getByRole('button', { name: '下一步：解压制品' }).click();
  await page.getByRole('button', { name: '下载、解压并校验', exact: true }).click();
  await expect(page.getByText(/本机磁盘空间不足/)).toBeVisible();
  await page.getByRole('button', { name: '解压并校验', exact: true }).click();
  await expect(page.locator('.prepare-panel .el-alert')).toContainText('交付包已准备就绪');
  const calls = await page.evaluate(() => window.__deployTestCalls);
  expect(calls.filter(({ command }) => command === 'download_artifact')).toHaveLength(1);
  expect(calls.filter(({ command }) => command === 'open_artifact_bundle_version')).toHaveLength(1);
});
