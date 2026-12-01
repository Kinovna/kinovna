import { WatchReporter as SharedReporter, type PlaybackPlan, type PlayerAdapter } from '@kinovna/player';
import { session } from './session.ts';

/** Playback progress of the web session (shared implementation in @kinovna/player). */
export class WatchReporter extends SharedReporter {
	constructor(itemId: string, plan: PlaybackPlan, adapter: PlayerAdapter) {
		super(session, itemId, plan, adapter);
	}
}
