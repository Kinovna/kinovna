export { i18n, t, errorMessage, setLocale, LANGUAGES, type Language, type Dictionary, type Params } from './i18n.svelte';
export { EventStream, type ServerEvent } from './events.svelte';
export { Notifications, type Notification } from './notifications.svelte';
export { SubtitleStyleStore, DEFAULT_SUBTITLE_LOOK, type SubtitleStyleSetting } from './subtitle-style.svelte';
export { Session, localTokenStore, type User, type Platform } from './session.svelte';
export { LIBRARY_STAFF, PERMISSIONS, SEES_ALL_EVENTS, type Permission } from './permissions';
export { formatBytes, formatClock, formatDuration, formatRuntime, formatRating, formatDateTime, formatDate, deviceName, deviceInfo } from './format';
export { desktopShell, isDesktop, isDesktopShellPage, devicePlatform, appVersion, canSelfUpdate, storeManaged, type DesktopShell } from './platform';
export { ApiError, unwrap, type Schemas } from '@kinovna/api-client';
export {
	AGE_LIMITS,
	PROFILE_COLORS,
	profileColor,
	loadProfiles,
	isPinRequired,
	isAccessExpired,
	unlockTitle,
	type Profile,
	type Profiles,
	type Restriction,
	type UnlockResult
} from './profiles';
export { isNewerVersion, latestClientRelease, platformAssets, availableUpdate, type ClientRelease, type ClientAsset } from './updates';
export {
	knownBlocks,
	defaultDescending,
	episodeCode,
	cardText,
	versionName,
	versionOptions,
	choosePreferredVersion,
	listName,
	jobLabel,
	crewByJob,
	rolesLabel,
	initials,
	LANGUAGE_CODES,
	languageName,
	trackName,
	pickSeason,
	type HomeBlock,
	type BlockItem
} from './content';
