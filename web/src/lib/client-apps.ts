import { Laptop, Monitor, MonitorPlay, MonitorSmartphone, Smartphone, Terminal, Tv, TvMinimal, TvMinimalPlay } from '@lucide/svelte';
import type { Component } from 'svelte';

/**
 * Public repo with the client installation packages. The "Clients" workflow copies every release into it
 * (the development repo is private, nobody without access can download its releases).
 */
export const RELEASES_REPO = 'Kinovna/kinovna-releases';

export interface ReleaseAsset {
	name: string;
	size: number;
	url: string;
}

export interface Release {
	version: string;
	publishedAt: string;
	pageUrl: string;
	assets: ReleaseAsset[];
}

interface GithubRelease {
	tag_name: string;
	published_at: string;
	html_url: string;
	assets: { name: string; size: number; browser_download_url: string }[];
}

/** Latest release from GitHub (public API, CORS allowed). */
export async function latestRelease(): Promise<Release> {
	const response = await fetch(`https://api.github.com/repos/${RELEASES_REPO}/releases/latest`, {
		headers: { Accept: 'application/vnd.github+json' }
	});
	if (!response.ok) throw new Error(`GitHub ${response.status}`);
	const release = (await response.json()) as GithubRelease;
	const version = release.tag_name.replace(/^v/, '');
	// The release may also contain files of older versions or dev builds: keep only this version's.
	const own = (file: string) => file.split(`-${version}`).slice(1).some((rest) => /^(-|\.(?!\d))/.test(rest));
	return {
		version,
		publishedAt: release.published_at,
		pageUrl: release.html_url,
		assets: release.assets
			.filter((a) => own(a.name))
			.map((a) => ({ name: a.name, size: a.size, url: a.browser_download_url }))
	};
}

export type PlatformId = 'android' | 'androidtv' | 'windows' | 'macos' | 'linux' | 'webos' | 'tizen' | 'ios' | 'tvos';

/** Instruction step: text `apps.<platform>.steps.<key>`, optionally a command to copy. */
export interface InstallStep {
	key: string;
	/** Command; receives the platform's found files in the same order as `files`. */
	command?: (files: ReleaseAsset[]) => string;
	/** Show a direct link to the first file (to type into a TV) for copying. */
	link?: boolean;
}

export interface ClientPlatform {
	id: PlatformId;
	icon: Component<{ size?: number }>;
	/** Files to download (name patterns), in button order. */
	files: RegExp[];
	steps: InstallStep[];
}

const name = (files: ReleaseAsset[], index = 0) => files[index]?.name ?? '';

export const CLIENT_PLATFORMS: ClientPlatform[] = [
	{
		id: 'android',
		icon: Smartphone,
		files: [/^kinovna-android-[\d.]+\.apk$/],
		steps: [{ key: 'download' }, { key: 'unknownSources' }, { key: 'install' }, { key: 'signIn' }]
	},
	{
		id: 'androidtv',
		icon: Tv,
		files: [/^kinovna-androidtv-.*\.apk$/],
		steps: [
			{ key: 'downloader' },
			{ key: 'unknownSources' },
			{ key: 'enterLink', link: true },
			{ key: 'pair' },
			{ key: 'adb', command: (f) => `adb install -r ${name(f)}` }
		]
	},
	{
		id: 'windows',
		icon: Monitor,
		files: [/windows.*setup\.exe$/],
		steps: [{ key: 'run' }, { key: 'smartScreen' }, { key: 'signIn' }]
	},
	{
		id: 'macos',
		icon: Laptop,
		files: [/macos.*\.dmg$/],
		steps: [
			{ key: 'drag' },
			{ key: 'quarantine', command: () => 'xattr -dr com.apple.quarantine /Applications/Kinovna.app' },
			{ key: 'signIn' }
		]
	},
	{
		id: 'linux',
		icon: Terminal,
		files: [/linux.*\.deb$/, /linux.*\.AppImage$/],
		steps: [
			{ key: 'mpv', command: () => 'sudo apt install mpv   # Fedora: sudo dnf install mpv' },
			{ key: 'deb', command: (f) => `sudo apt install ./${name(f, 0)}` },
			{ key: 'appImage', command: (f) => `chmod +x ${name(f, 1)} && ./${name(f, 1)}` }
		]
	},
	{
		id: 'webos',
		icon: TvMinimal,
		files: [/webos.*\.ipk$/],
		steps: [
			{ key: 'devMode' },
			{ key: 'cli', command: () => 'npm install -g @webos-tools/cli\nares-setup-device' },
			{ key: 'install', command: (f) => `ares-install --device tv ${name(f)}` },
			{ key: 'extend' }
		]
	},
	{
		id: 'tizen',
		icon: MonitorPlay,
		files: [/tizen.*\.wgt$/],
		steps: [
			{ key: 'certificate' },
			{ key: 'devMode' },
			{ key: 'connect', command: () => 'sdb connect <TV IP>\nsdb devices' },
			{ key: 'install', command: (f) => `tizen install -n ${name(f)} -t <TV name from sdb devices>` }
		]
	},
	{
		id: 'ios',
		icon: MonitorSmartphone,
		files: [/^kinovna-ios-.*\.ipa$/],
		steps: [{ key: 'sideload' }, { key: 'trust' }, { key: 'expiry' }]
	},
	{
		id: 'tvos',
		icon: TvMinimalPlay,
		files: [/^kinovna-tvos-.*\.ipa$/],
		steps: [{ key: 'sideload' }, { key: 'expiry' }]
	}
];

/** Release files for a platform (in `files` order, missing ones skipped). */
export function platformFiles(platform: ClientPlatform, release: Release): ReleaseAsset[] {
	return platform.files.flatMap((pattern) => release.assets.find((a) => pattern.test(a.name)) ?? []);
}

/** Platform of the device the page is open on (based on the browser). */
export function detectPlatform(userAgent = navigator.userAgent): PlatformId | null {
	if (/Web0S|webOS|NetCast/i.test(userAgent)) return 'webos';
	if (/Tizen/i.test(userAgent)) return 'tizen';
	if (/Android/i.test(userAgent)) return /\bTV\b|AFT|BRAVIA|GoogleTV|SMART-TV/i.test(userAgent) ? 'androidtv' : 'android';
	if (/iPhone|iPad|iPod/.test(userAgent) || (/Macintosh/.test(userAgent) && navigator.maxTouchPoints > 1)) return 'ios';
	if (/AppleTV|tvOS/i.test(userAgent)) return 'tvos';
	if (/Windows/.test(userAgent)) return 'windows';
	if (/Macintosh|Mac OS X/.test(userAgent)) return 'macos';
	if (/Linux|X11/.test(userAgent)) return 'linux';
	return null;
}
