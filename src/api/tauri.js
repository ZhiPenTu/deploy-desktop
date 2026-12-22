// Stable public facade: feature code imports desktop operations only from this file.
export {
  isDesktopApp,
  selectLocalPath,
  selectLocalSavePath,
  reportClientEvent,
  setCommandTrace
} from './desktop.js';

export {
  listArtifactSources,
  lookupYunxiaoPipelineInfo,
  saveArtifactSource,
  deleteArtifactSource,
  listArtifactTokens,
  saveArtifactToken,
  deleteArtifactToken,
  fetchArtifactRelease,
  listArtifactReleases,
  listCachedArtifactReleases,
  downloadArtifact,
  openArtifactBundle,
  openArtifactBundleVersion,
  deleteLocalBundle,
  openArtifactRunUrl,
  prepareLocalArtifactBundle
} from './commands/artifacts.js';

export {
  listConnectionInventory,
  saveSshCredential,
  deleteSshCredential,
  saveManagedHost,
  deleteManagedHost,
  setActiveManagedHost,
  testManagedHostConnection,
  setupManagedHostAccess
} from './commands/connections.js';

export {
  openSshTerminal,
  fixLocalDockerPermission,
  installOfflineDockerEngine,
  installRemoteDockerEngine,
  installDockerEngineAuto,
  predownloadDockerBundle,
  listDockerBundleArchitectures,
  downloadDockerBundle,
  uploadDockerBundle,
  listDockerOfflinePackages,
  downloadDockerOfflinePackage,
  loadOfflineImages,
  exportDeploymentImages,
  pullDeploymentImages,
  prepareLocalDeploymentImages,
  registerDeploymentImageBindings,
  inspectBundlePlan,
  inspectBundleConfig,
  inspectDeploymentReview,
  cleanupConflictContainers,
  updateRemoteDeployment,
  updateLocalDeployment,
  deployLocalVersion,
  deployRemoteVersion,
  inspectDeploymentTransaction,
  recoverDeploymentTransaction,
  installBundle,
  onRemoteUpdateProgress
} from './commands/deployment.js';

export {
  scanLocalImageBundle,
  inspectRemoteImageBundle,
  uploadRemoteImageBundle,
  importRemoteImageBundle,
  removeRemoteImageFiles,
  getImageLibrarySettings,
  saveImageLibrarySettings,
  listLocalDockerImages,
  pullLocalDockerImage,
  removeLocalDockerImages,
  exportLocalDockerImages,
  importOfflinePackages,
  scanOfflinePackages,
  removeOfflinePackages,
  onImageLibraryProgress,
  onImageManagerProgress
} from './commands/images.js';

export {
  listRegistrySources,
  saveRegistrySource,
  deleteRegistrySource,
  testRegistrySource,
  loadImageManifest,
  pullManifestImagesRemote,
  pullManifestImagesLocal,
  onRegistryProgress
} from './commands/registry.js';

export {
  checkLocalEnv,
  checkRemoteEnv,
  getContainersStatus,
  dockerComposeAction,
  getServiceLogs,
  remoteDockerComposeAction,
  inspectRemoteDeployment,
  getRemoteContainersStatus,
  getRemoteServiceLogs
} from './commands/monitoring.js';

export {
  inspectDeploymentBackups,
  cleanDeploymentBackups,
  inspectRemoteDeploymentBackups,
  cleanRemoteDeploymentBackups
} from './commands/maintenance.js';

export {
  checkDockerInstallation,
  openDockerInstallation,
  checkAppUpdate,
  installAppUpdate
} from './commands/settings.js';

export {
  listProjects,
  createProject,
  updateProject,
  deleteProject,
  getProjectEnv,
  saveProjectEnv,
  fetchProjectEnvFromTarget,
  discoverHostDeployments,
  openLocalDirectory,
  setActiveProject,
  getActiveProjectContext,
  activateProjectBundle
} from './commands/projects.js';

export {
  readRuntimeLogs,
  clearRuntimeLogs,
  openRuntimeLogDir,
  setRuntimeLogLevel,
  getRuntimeLogSettings,
  setRuntimeLogDir,
  reportClientEvent as reportRuntimeEvent
} from './commands/logs.js';

export {
  scanUsbMedia,
  listLocalArtifactBundles,
  listLocalDockerBundles,
  verifyUsbEntry,
  exportUsbMedia,
  importUsbImage
} from './commands/usb.js';
