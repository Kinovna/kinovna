import { session } from '#lib/session.ts';
import { choosePreferredVersion as choose } from '@kinovna/core';

export { versionName, versionOptions } from '@kinovna/core';

/** Remembers the version „Play“ uses (for a series all its episodes), `null` = automatic. */
export function choosePreferredVersion(itemId: string, fileId: string | null): Promise<void> {
	return choose(session.client, itemId, fileId);
}
