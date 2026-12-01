// Parental lock in the web app: unlocking a locked title with the account PIN.

import { session } from '#lib/session.ts';
import { unlockWithPin as unlock } from '@kinovna/ui';

/** Asks for the account PIN and unlocks the title. Resolves to `false` when cancelled. */
export function unlockWithPin(itemId: string): Promise<boolean> {
	return unlock(session.client, itemId);
}
