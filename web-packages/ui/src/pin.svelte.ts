// Promise-based PIN dialog, rendered by <DialogHost>.
// Separate entry `@kinovna/ui/pin` as well: the TV renders its own dialog without the Tailwind components.

import { t, unlockTitle } from '@kinovna/core';

export interface PinOptions {
	title: string;
	message: string;
	confirmLabel?: string;
	/** Checks the PIN; `null` = accepted, otherwise the error shown under the dots. */
	submit: (pin: string) => Promise<string | null>;
}

interface Pending extends PinOptions {
	resolve: (value: boolean) => void;
}

class PinState {
	current = $state<Pending | null>(null);

	ask(options: PinOptions): Promise<boolean> {
		this.current?.resolve(false);
		return new Promise((resolve) => {
			this.current = { ...options, resolve };
		});
	}

	finish(value: boolean) {
		this.current?.resolve(value);
		this.current = null;
	}
}

export const pinState = new PinState();

/** Asks for a PIN until `submit` accepts it. Resolves to `false` when cancelled. */
export function askPin(options: PinOptions): Promise<boolean> {
	return pinState.ask(options);
}

const UNLOCK_ERRORS = {
	wrong: 'parental.wrongPin',
	noPin: 'parental.noPin',
	tooMany: 'parental.tooMany'
} as const;

/**
 * Parental lock: asks for the account PIN and unlocks the title (movie or series) of `itemId`.
 * Resolves to `false` when cancelled.
 */
export function unlockWithPin(client: Parameters<typeof unlockTitle>[0], itemId: string): Promise<boolean> {
	return askPin({
		title: t('parental.unlockTitle'),
		message: t('parental.unlockMessage'),
		submit: async (pin) => {
			const result = await unlockTitle(client, itemId, pin);
			return result === 'ok' ? null : t(UNLOCK_ERRORS[result]);
		}
	});
}
