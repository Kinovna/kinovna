// Permission keys of the server core (plugins add `plugin.<id>.use` and their own).

export const PERMISSIONS = {
	playbackDownload: 'playback.download',
	playbackTranscode: 'playback.transcode',
	listsCreate: 'lists.create',
	listsShare: 'lists.share',
	devicesPair: 'devices.pair',
	profilePassword: 'profile.password',
	libraryAdd: 'library.add',
	libraryEdit: 'library.edit',
	libraryDelete: 'library.delete',
	libraryDeleteFiles: 'library.delete_files',
	libraryPending: 'library.pending',
	subtitlesDownload: 'subtitles.download',
	subtitlesUpload: 'subtitles.upload',
	audioGenerate: 'audio.generate',
	storageManage: 'storage.manage',
	tasksRun: 'tasks.run',
	tasksSchedule: 'tasks.schedule',
	pluginsInstall: 'plugins.install',
	pluginsConfigure: 'plugins.configure',
	settingsManage: 'settings.manage',
	usersManage: 'users.manage',
	rolesManage: 'roles.manage',
	devicesManage: 'devices.manage',
	systemOverview: 'system.overview',
	systemInfo: 'system.info',
	systemLogs: 'system.logs'
} as const;

export type Permission = (typeof PERMISSIONS)[keyof typeof PERMISSIONS];

const P = PERMISSIONS;

/** Permissions under which the user sees all live server events (jobs, finds, file changes). */
export const SEES_ALL_EVENTS: readonly string[] = [
	P.systemInfo,
	P.libraryAdd,
	P.libraryEdit,
	P.libraryDelete,
	P.libraryPending,
	P.tasksRun,
	P.storageManage
];

/** Any work on the titles of the library (shows the administration of an item). */
export const LIBRARY_STAFF: readonly string[] = [P.libraryAdd, P.libraryEdit, P.libraryDelete];
