// Client app versions: comparing them and finding the newest release for a platform.

import { unwrap, type KinovnaClient, type Schemas } from '@kinovna/api-client';

export type ClientRelease = Schemas['ClientRelease'];
export type ClientAsset = Schemas['ClientAsset'];

/** Numeric parts of a version (`v0.1.16-beta` → [0, 1, 16]). */
function parts(version: string): number[] {
	return version
		.replace(/^v/, '')
		.split(/[-+]/)[0]
		.split('.')
		.map((p) => Number.parseInt(p, 10) || 0);
}

/** Is `latest` a newer version than `current`? */
export function isNewerVersion(latest: string, current: string): boolean {
	const a = parts(latest);
	const b = parts(current);
	for (let i = 0; i < Math.max(a.length, b.length); i++) {
		const diff = (a[i] ?? 0) - (b[i] ?? 0);
		if (diff !== 0) return diff > 0;
	}
	return false;
}

/** Latest client release known to the server (`null` when it could not be determined). */
export async function latestClientRelease(client: KinovnaClient): Promise<ClientRelease | null> {
	try {
		return (await unwrap(client.GET('/api/v1/clients/latest'))) ?? null;
	} catch {
		return null;
	}
}

/** Packages of the release for the platform (Linux has AppImage and deb). */
export function platformAssets(release: ClientRelease, platform: string): ClientAsset[] {
	return release.assets.filter((a) => a.platform === platform);
}

/**
 * Update offered to an app: the release, when it is newer than `current` and has a package for
 * the platform (a browser has nothing to update).
 */
export function availableUpdate(
	release: ClientRelease | null,
	platform: string,
	current: string | null | undefined
): ClientRelease | null {
	if (!release || !current || !isNewerVersion(release.version, current)) return null;
	return platformAssets(release, platform).length > 0 ? release : null;
}
