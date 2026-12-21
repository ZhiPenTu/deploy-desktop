/**
 * 测试用桌面后端替身：只在浏览器里模拟 Tauri 的 invoke 通道，
 * 供界面测试覆盖有数据时的交互。它不代表真实 Rust、Docker 或 SSH 行为。
 */
export async function useDesktopBackend(
  page,
  {
    hosts = [],
    credentials = [],
    artifactSources = [],
    artifactTokens = [],
    artifactReleases = [],
    dockerImages = [],
    registrySources = [],
    offlineDir = '',
    offlinePackages = [],
    projects = [],
    activeProjectId = '',
    dockerInstallation = { os: 'linux', installed: true, version: 'Docker version 27.0.0' },
    localEnv = null,
    remoteEnv = null,
    dialogPath = '',
    dockerOfflineCatalog = null,
    localDockerBundles = [],
    preparedBundle = null,
    bundlePlan = null,
    bundleConfig = null,
    deploymentReview = null,
    deploymentTransaction = null,
    containers = [],
    bundle = null,
    remoteImageBundle = null,
    usbMedia = null,
    usbLocalBundles = [],
    usbExportResult = null,
    usbVerification = { valid: true, message: '校验通过' },
    usbImageImport = null,
    artifactDownload = null,
    openedBundle = null
  } = {}
) {
  await page.addInitScript(({
    initialHosts,
    initialCredentials,
    initialSources,
    initialTokens,
    initialReleases,
    initialImages,
    initialRegistrySources,
    initialOfflineDir,
    initialPackages,
    initialProjects,
    initialActiveProjectId,
    initialDockerInstallation,
    initialLocalEnv,
    initialRemoteEnv,
    initialDialogPath,
    initialDockerOfflineCatalog,
    initialLocalDockerBundles,
    initialPreparedBundle,
    initialBundlePlan,
    initialBundleConfig,
    initialDeploymentReview,
    initialDeploymentTransaction,
    initialContainers,
    initialBundle,
    initialRemoteImageBundle,
    initialUsbMedia,
    initialUsbLocalBundles,
    initialUsbExportResult,
    initialUsbVerification,
    initialUsbImageImport,
    initialArtifactDownload,
    initialOpenedBundle
  }) => {
    const state = {
      hosts: structuredClone(initialHosts),
      credentials: structuredClone(initialCredentials),
      sources: structuredClone(initialSources),
      tokens: structuredClone(initialTokens),
      releases: structuredClone(initialReleases),
      images: structuredClone(initialImages),
      registrySources: structuredClone(initialRegistrySources),
      offlineDir: initialOfflineDir,
      packages: structuredClone(initialPackages),
      projects: structuredClone(initialProjects),
      activeProjectId: initialActiveProjectId || initialProjects[0]?.id || '',
      dockerInstallation: structuredClone(initialDockerInstallation),
      localEnv: structuredClone(initialLocalEnv),
      remoteEnv: structuredClone(initialRemoteEnv),
      dialogPath: initialDialogPath,
      dockerOfflineCatalog: structuredClone(initialDockerOfflineCatalog),
      localDockerBundles: structuredClone(initialLocalDockerBundles),
      preparedBundle: structuredClone(initialPreparedBundle),
      bundlePlan: structuredClone(initialBundlePlan),
      bundleConfig: structuredClone(initialBundleConfig),
      deploymentReview: structuredClone(initialDeploymentReview),
      deploymentTransaction: structuredClone(initialDeploymentTransaction),
      containers: structuredClone(initialContainers),
      boundBundle: structuredClone(initialBundle),
      remoteImageBundle: structuredClone(initialRemoteImageBundle),
      usbMedia: structuredClone(initialUsbMedia),
      usbLocalBundles: structuredClone(initialUsbLocalBundles),
      usbExportResult: structuredClone(initialUsbExportResult),
      usbVerification: structuredClone(initialUsbVerification),
      usbImageImport: structuredClone(initialUsbImageImport),
      artifactDownload: structuredClone(initialArtifactDownload),
      openedBundle: structuredClone(initialOpenedBundle),
      bundleDownloaded: {},
      activeHostId: ''
    };
    const callbacks = new Map();
    let nextCallbackId = 1;
    let nextHostId = state.hosts.length + 1;

    // 真实 IPC 每次都会反序列化出新对象，这里同样返回副本，
    // 避免页面收到与上次相同的数组引用而漏掉响应式更新。
    const inventory = () => ({
      credentials: state.credentials.map((item) => ({ ...item })),
      hosts: state.hosts.map((item) => ({ ...item })),
      activeHostId: state.activeHostId
    });

    const projectStore = () => ({
      schemaVersion: 1,
      activeProjectId: state.activeProjectId,
      projects: state.projects.map((item) => ({ ...item }))
    });

    window.isTauri = true;
    window.__deployTestCalls = [];
    window.__TAURI_INTERNALS__ = {
      transformCallback(callback) {
        const id = nextCallbackId++;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id) {
        callbacks.delete(id);
      },
      convertFileSrc(path) {
        return path;
      },
      async invoke(command, args = {}) {
        window.__deployTestCalls.push({ command, args });
        switch (command) {
          case 'check_docker_installation':
            if (!state.dockerInstallation) throw '无法读取 Docker 安装状态，请重新检测。';
            return structuredClone(state.dockerInstallation);
          case 'open_docker_installation':
            return null;
          case 'list_connection_inventory':
            return inventory();
          case 'save_managed_host': {
            const index = state.hosts.findIndex((item) => item.id && item.id === args.host.id);
            const saved = {
              id: args.host.id || `host-${nextHostId++}`,
              kind: args.host.kind,
              name: args.host.name,
              address: args.host.address,
              port: args.host.port,
              credentialId: args.host.credentialId,
              notes: args.host.notes,
              updatedAt: 1_760_000_000_000
            };
            if (index >= 0) state.hosts[index] = saved;
            else state.hosts.push(saved);
            return saved;
          }
          case 'delete_managed_host':
            state.hosts = state.hosts.filter((item) => item.id !== args.id);
            return inventory();
          case 'list_projects':
            return projectStore();
          case 'set_active_project':
            state.activeProjectId = args.id;
            return projectStore();
          case 'get_active_project_context': {
            const project = state.projects.find((item) => item.id === state.activeProjectId) || null;
            return {
              project: project ? { ...project } : null,
              bundle: state.boundBundle ? { ...state.boundBundle } : null,
              deployDir: project?.installDir || ''
            };
          }
          case 'plugin:dialog|open':
            return state.dialogPath || null;
          case 'plugin:dialog|save':
            return state.dialogPath || null;
          case 'list_docker_offline_packages':
            if (!state.dockerOfflineCatalog) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.dockerOfflineCatalog);
          case 'download_docker_offline_package':
            return {
              path: args.savePath,
              sizeBytes: 623748528,
              sha256: 'test-digest'
            };
          case 'list_local_docker_bundles':
            return structuredClone(state.localDockerBundles || []);
          case 'fix_local_docker_permission':
            return {
              readyNow: true,
              message: '已授予当前用户 Docker 访问权限，无需重新登录，可立即继续操作。'
            };
          case 'list_docker_bundle_architectures': {
            const allVersions = ['27.5.1', '24.0.9'];
            const architectures = [];
            for (const [arch, label] of [
              ['x86_64', 'AMD64（x86_64）'],
              ['aarch64', 'ARM64（aarch64）']
            ]) {
              const versions = args.online
                ? allVersions
                : ['24.0.9', ...allVersions.filter((version) => state.bundleDownloaded[`${arch}@${version}`])];
              for (const version of [...new Set(versions)]) {
                const key = `${arch}@${version}`;
                architectures.push({
                  arch,
                  label,
                  version,
                  composeVersion: '2.24.7',
                  engineFile: `docker-${version}.tgz`,
                  composeFile: 'docker-compose',
                  downloaded: state.bundleDownloaded[key],
                  sizeBytes: state.bundleDownloaded[key] ? 68 * 1024 * 1024 : 0
                });
              }
            }
            return {
              architectures,
              defaultArch: 'x86_64',
              defaultVersion: '24.0.9',
              downloadDir: '/tmp/downloads',
              warnings: []
            };
          }
          case 'download_docker_bundle':
            return {
              arch: args.arch,
              path: args.savePath,
              sizeBytes: 134217728,
              sha256: 'bundle-digest',
              engineSha256: 'engine-digest',
              composeSha256: 'compose-digest'
            };
          case 'upload_docker_bundle':
            return `${args.remoteDir}/docker-engine`;
          case 'predownload_docker_bundle': {
            const target = args.arch || (args.host ? 'aarch64' : 'x86_64');
            const version = args.engineVersion || '24.0.9';
            state.bundleDownloaded[`${target}@${version}`] = true;
            return {
              arch: target,
              version,
              path: `/tmp/deploy-desktop/docker-bundles/docker-bundle-${target}-${version}.tgz`,
              sizeBytes: 68 * 1024 * 1024
            };
          }
          case 'install_docker_engine_auto': {
            const steps = [
              { step: '1', status: 'success', message: '已找到 Docker 静态二进制包' },
              { step: '2', status: 'success', message: '架构校验通过: x86_64' },
              { step: '7', status: 'success', message: 'Docker 守护进程运行正常: Docker version 24.0.9' },
              { step: '8', status: 'success', message: 'Docker Compose 可用: Docker Compose version v2.24.7' }
            ];
            if (state.localEnv) {
              state.localEnv = {
                ...state.localEnv,
                docker_installed: true,
                docker_running: true,
                compose_installed: true,
                is_ready: true,
                issues: []
              };
            }
            if (state.remoteEnv) {
              state.remoteEnv = {
                ...state.remoteEnv,
                docker_installed: true,
                docker_running: true,
                compose_installed: true,
                is_ready: true,
                issues: []
              };
            }
            return {
              success: true,
              arch: 'x86_64',
              steps,
              dockerVersion: 'Docker version 24.0.9',
              errorMessage: null
            };
          }
          case 'get_containers_status':
            return state.containers.map((item) => ({ ...item }));
          case 'get_remote_containers_status':
            return state.containers.map((item) => ({ ...item }));
          case 'inspect_remote_image_bundle':
            if (!state.remoteImageBundle) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.remoteImageBundle);
          case 'upload_remote_image_bundle':
            return args.files.map((name) => `${name} 上传完成`);
          case 'import_remote_image_bundle':
            return args.files.map((name) => `${name}: Loaded image`);
          case 'remove_remote_image_files':
            return `已删除目标机镜像包: ${args.files.join('、')}`;
          case 'prepare_local_artifact_bundle':
            if (!state.preparedBundle) throw '当前操作暂不可用，请在桌面应用中重试。';
            return { ...state.preparedBundle };
          case 'activate_project_bundle': {
            const index = state.projects.findIndex((item) => item.id === args.projectId);
            if (index < 0) throw '请先在「项目管理」中新建项目并选择目标主机';
            state.projects[index] = {
              ...state.projects[index],
              lastBundleDir: args.bundleDir,
              lastVersion: args.version
            };
            state.boundBundle = { dir: args.bundleDir, version: args.version };
            return projectStore();
          }
          case 'inspect_deployment_review':
            if (!state.deploymentReview) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.deploymentReview);
          case 'inspect_deployment_transaction':
            return { transaction: state.deploymentTransaction ? structuredClone(state.deploymentTransaction) : null };
          case 'deploy_local_version':
          case 'deploy_remote_version':
            return {
              success: true,
              recovered: false,
              recoveryFailed: false,
              stage: 'committed',
              version: state.preparedBundle?.version || '',
              previousVersion: '',
              transactionId: 'test-transaction',
              snapshotDir: '/srv/deploy-demo/.deploy-desktop/transactions/test-transaction',
              error: null,
              output: args.dryRun ? '预检通过：未停止服务，也未修改目标。' : '完整版本部署成功',
              durationSecs: 1,
              status: null
            };
          case 'recover_deployment_transaction':
            return {
              success: false,
              recovered: true,
              recoveryFailed: false,
              stage: 'recovered',
              version: 'v1.4.0',
              previousVersion: 'v1.3.0',
              transactionId: 'test-transaction',
              snapshotDir: '/srv/deploy-demo/.deploy-desktop/transactions/test-transaction',
              error: '新版本启动失败',
              output: '已恢复上一版本',
              durationSecs: 1,
              status: null
            };
          case 'inspect_bundle_plan':
            if (!state.bundlePlan) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.bundlePlan);
          case 'inspect_bundle_config':
            if (!state.bundleConfig) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.bundleConfig);
          case 'check_local_env':
            if (!state.localEnv) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.localEnv);
          case 'check_remote_env':
            if (!state.remoteEnv) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.remoteEnv);
          case 'list_artifact_sources':
            return state.sources.map((item) => ({ ...item }));
          case 'download_artifact':
            if (!state.artifactDownload) throw '当前操作暂不可用，请在桌面应用中重试。';
            {
              const result = structuredClone(state.artifactDownload);
              // 下载只保留原包：列表与制品源状态按原包标记已下载，不产生解压目录。
              const release = state.releases.find((item) => item.version === result.version);
              if (release) {
                release.localArchive = result.archive;
                release.localDir = '';
              }
              const source = state.sources.find((item) => item.id === args.id);
              if (source) {
                source.lastVersion = result.version;
                source.lastBundleDir = '';
                source.lastBundleArchive = result.archive;
              }
              return result;
            }
          case 'open_artifact_bundle':
          case 'open_artifact_bundle_version':
            if (!state.openedBundle) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.openedBundle);
          case 'save_artifact_source': {
            const saved = {
              ...args.source,
              id: args.source.id || `src-${state.sources.length + 1}`,
              hasToken: Boolean(args.source.tokenId),
              lastVersion: '',
              lastBundleDir: ''
            };
            const index = state.sources.findIndex((item) => item.id === saved.id);
            if (index >= 0) state.sources[index] = saved;
            else state.sources.push(saved);
            return saved;
          }
          case 'list_artifact_tokens':
            return state.tokens.map((item) => ({
              ...item,
              inUse: state.sources.filter((source) => source.tokenId === item.id).length
            }));
          case 'save_artifact_token': {
            const saved = {
              id: args.token.id || `tok-${state.tokens.length + 1}`,
              name: args.token.name,
              hasToken: true,
              inUse: 0,
              createdAt: 1,
              updatedAt: 1
            };
            const index = state.tokens.findIndex((item) => item.id === saved.id);
            if (index >= 0) state.tokens[index] = saved;
            else state.tokens.push(saved);
            return saved;
          }
          case 'delete_artifact_token':
            state.tokens = state.tokens.filter((item) => item.id !== args.id);
            return null;
          case 'list_registry_sources':
            return state.registrySources.map((item) => ({ ...item }));
          case 'list_cached_artifact_releases':
            return { page: 1, hasMore: false, items: [] };
          case 'list_artifact_releases':
            return {
              page: args.page || 1,
              hasMore: false,
              items: state.releases.map((item) => ({ ...item }))
            };
          case 'get_image_library_settings':
            return {
              offlineDir: state.offlineDir,
              dockerBundleDir: '/tmp/downloads',
              artifactDir: '/tmp/artifacts'
            };
          case 'list_local_docker_images':
            return state.images.map((item) => ({ ...item }));
          case 'download_docker_offline_package':
            return null;
          case 'export_local_docker_images':
            return args.references.map((reference) => {
              const name = `${reference.replace(/[^a-zA-Z0-9_.-]+/g, '_')}.tar`;
              return {
                reference,
                fileName: name,
                path: `${state.offlineDir}/${name}`,
                sizeBytes: 1024,
                success: true,
                message: '已导出'
              };
            });
          case 'open_local_directory':
            return null;
          case 'setup_managed_host_access':
            return {
              success: false,
              host: '192.0.2.10',
              user: 'deploy',
              latencyMs: null,
              message:
                '自动下发公钥失败: Windows 不支持使用密码自动下发公钥，请改用密钥登录，或手动将公钥添加到目标机\n请手动将以下公钥追加到远程的 ~/.ssh/authorized_keys:\nssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestPublicKeyOnly deploy@test'
            };
          case 'open_ssh_terminal':
            return null;
          case 'scan_offline_packages':
            return {
              offlineDir: state.offlineDir,
              exists: true,
              totalBytes: state.packages.reduce((sum, item) => sum + item.sizeBytes, 0),
              files: state.packages.map((item) => ({ ...item }))
            };
          case 'scan_usb_media':
            return state.usbMedia
              ? structuredClone(state.usbMedia)
              : {
                  selectedDir: args.mediaDir,
                  rootDir: `${args.mediaDir}/部署舱介质`,
                  exists: false,
                  writable: true,
                  entries: [],
                  totalBytes: 0
                };
          case 'list_local_artifact_bundles':
            return structuredClone(state.usbLocalBundles);
          case 'export_usb_media':
            if (!state.usbExportResult) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.usbExportResult);
          case 'verify_usb_entry':
            return structuredClone(state.usbVerification);
          case 'import_usb_image':
            if (!state.usbImageImport) throw '当前操作暂不可用，请在桌面应用中重试。';
            return structuredClone(state.usbImageImport);
          case 'log_client_event':
            return null;
          case 'register_deployment_image_bindings':
            return null;
          default:
            throw '当前操作暂不可用，请在桌面应用中重试。';
        }
      }
    };
  }, {
    initialHosts: hosts,
    initialCredentials: credentials,
    initialSources: artifactSources,
    initialTokens: artifactTokens,
    initialReleases: artifactReleases,
    initialImages: dockerImages,
    initialRegistrySources: registrySources,
    initialOfflineDir: offlineDir,
    initialPackages: offlinePackages,
    initialProjects: projects,
    initialActiveProjectId: activeProjectId,
    initialDockerInstallation: dockerInstallation,
    initialLocalEnv: localEnv,
    initialRemoteEnv: remoteEnv,
    initialDialogPath: dialogPath,
    initialDockerOfflineCatalog: dockerOfflineCatalog,
    initialLocalDockerBundles: localDockerBundles,
    initialPreparedBundle: preparedBundle,
    initialBundlePlan: bundlePlan,
    initialBundleConfig: bundleConfig,
    initialDeploymentReview: deploymentReview,
    initialDeploymentTransaction: deploymentTransaction,
    initialContainers: containers,
    initialBundle: bundle,
    initialRemoteImageBundle: remoteImageBundle,
    initialUsbMedia: usbMedia,
    initialUsbLocalBundles: usbLocalBundles,
    initialUsbExportResult: usbExportResult,
    initialUsbVerification: usbVerification,
    initialUsbImageImport: usbImageImport,
    initialArtifactDownload: artifactDownload,
    initialOpenedBundle: openedBundle
  });
}

export const remoteHost = {
  id: 'host-remote',
  kind: 'ssh',
  name: '测试服务器',
  address: '192.0.2.10',
  port: 2222,
  credentialId: 'credential-1',
  notes: '自动化测试数据',
  updatedAt: 1_760_000_000_000
};

export const sshCredential = {
  id: 'credential-1',
  name: '部署账号',
  username: 'deploy',
  privateKeyPath: '/home/tester/.ssh/id_ed25519',
  hasPassword: false,
  updatedAt: 1_760_000_000_000
};
